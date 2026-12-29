//! Fit a title in logical pixels so camera animation can reuse the same shaped result.
use super::*;
use graffitty_workspace_renderer::{BudgetBounds, fit_title};
use std::collections::HashMap;

/// Content fits kept across panes and tabs before the map starts over.
const MAX_SHARED_FITS: usize = 256;

/// Where a title is shown. Pane and tab titles are measured at different call
/// sites, so their fits are never shared; a Chromium pane's title is not
/// shortened as a path.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Terminal,
    Browser,
    Tab,
    Session,
}

impl Kind {
    fn of(target: WorkspaceTarget) -> Self {
        match target {
            WorkspaceTarget::Pane(id) if id >= pane_id::CHROMIUM_BASE => Self::Browser,
            WorkspaceTarget::Pane(_) => Self::Terminal,
            WorkspaceTarget::Tab(_) => Self::Tab,
            WorkspaceTarget::Session(_) => Self::Session,
        }
    }
}

/// Everything a fit depends on besides its budget.
#[derive(Clone, PartialEq, Eq, Hash)]
struct FitKey {
    kind: Kind,
    title: String,
    ordinal: Option<String>,
    progress: Option<i16>,
}

impl FitKey {
    fn is(&self, kind: Kind, title: &str, ordinal: Option<&str>, progress: Option<i16>) -> bool {
        self.kind == kind && self.title == title && self.ordinal.as_deref() == ordinal && self.progress == progress
    }
}

/// A fitted title and the budgets it stays exact for.
#[derive(Clone)]
struct Fit {
    bounds: BudgetBounds,
    text: SharedString,
    size: u8,
}

/// Pane and tab titles fitted to their budgets. A fit is reused while the
/// budget stays inside its exact [`BudgetBounds`], so camera motion reshapes a
/// title only when its text or size would change.
#[derive(Default)]
pub struct Titles {
    /// Each target's last fit, checked first.
    entries: BTreeMap<WorkspaceTarget, (FitKey, Fit)>,
    /// Fits by content, so panes showing the same title shape it once.
    shared: HashMap<FitKey, Fit>,
}

pub(super) fn ellipsis_width(window: &Window) -> f32 {
    line_width("…", window)
}

/// A pane title's width at its full size.
pub(super) fn line_width(text: &str, window: &Window) -> f32 {
    let mut style = window.text_style();
    style.font_family = pane_header::TITLE_FONT.into();
    style.font_weight = FontWeight::SEMIBOLD;
    let run = style.to_run(text.len());
    f32::from(window.text_system().layout_line(text, px(20.), &[run], None).width)
}

pub(super) fn tab_caption(
    caption: SharedString,
    font_size: u8,
    color: Hsla,
    window: &Window,
) -> AnyElement {
    let mut style = window.text_style();
    style.font_family = pane_header::TITLE_FONT.into();
    style.font_weight = FontWeight::SEMIBOLD;
    let size = px(f32::from(font_size));
    let run = style.to_run(caption.len());
    let line = window.text_system().shape_line(caption, size, &[run], None);
    div().flex_1().min_w_0().h_full().overflow_hidden()
        .child(canvas(|_, _, _| (), move |bounds, _, win, _| {
            let ascent = line.ascent.ceil();
            let leading = (bounds.size.height - ascent - line.descent.ceil()) / 2.;
            let baseline = bounds.top() + leading.floor() + ascent;
            // Stroke the text before painting any foreground. Color emoji use their own raster.
            for outline in [true, false] {
                for run in &line.runs {
                    for glyph in &run.glyphs {
                        let pen = point(bounds.left() + glyph.position.x, baseline + glyph.position.y);
                        if glyph.is_emoji {
                            if !outline { let _ = win.paint_emoji(pen, run.font_id, glyph.id, size); }
                        } else if outline {
                            let _ = win.paint_root_glyph_outline(pen, run.font_id, glyph.id, size, rgba(0x000000cc).into(), 32);
                        } else {
                            let _ = win.paint_root_glyph(pen, run.font_id, glyph.id, size, color);
                        }
                    }
                }
            }
        }).size_full())
        .into_any_element()
}

impl Titles {
    pub fn fit(
        &mut self,
        target: WorkspaceTarget,
        title: &str,
        ordinal: Option<&str>,
        budget: f32,
        window: &Window,
    ) -> (SharedString, u8) {
        self.fit_progress(target, title, ordinal, None, budget, window)
    }

    /// `fit` for a tab whose terminal reports progress: TerminalTabBar puts
    /// "N% " after the ordinal while a percentage is known.
    pub fn fit_progress(
        &mut self,
        target: WorkspaceTarget,
        title: &str,
        ordinal: Option<&str>,
        progress: Option<i16>,
        budget: f32,
        window: &Window,
    ) -> (SharedString, u8) {
        let key = match self.lookup(target, title, ordinal, progress, budget) {
            Ok(shown) => return shown,
            Err(key) => key,
        };
        let mut style = window.text_style();
        style.font_family = pane_header::TITLE_FONT.into();
        style.font_weight = FontWeight::SEMIBOLD;
        let run = style.to_run(0);
        let text_system = window.text_system();
        self.refit(target, key, budget, |candidate, size| {
            let mut run = run.clone();
            run.len = candidate.len();
            f32::from(text_system.layout_line(candidate, px(f32::from(size)), &[run], None).width)
        })
    }

    /// Shape at the wide end. Only the clip and path origin change during Expand.
    pub fn pane(&mut self, id: u64, title: &str, slot: f32, wide: f32, window: &Window) -> (SharedString, f32, bool) {
        let target = WorkspaceTarget::Pane(id);
        let (shown, _) = self.fit(target, title, None, wide, window);
        self.place(target, title, shown, slot)
    }

    /// Where the target's last fit `shown` sits in `slot`, and whether the
    /// slot clips it. A clipped path sits left of the slot (a leading
    /// ellipsis) with its last glyph on the slot's right edge.
    fn place(&self, target: WorkspaceTarget, title: &str, shown: SharedString, slot: f32) -> (SharedString, f32, bool) {
        let advance = self.entries[&target].1.bounds.min;
        let offset = graffitty_workspace_renderer::pane_title_offset(
            title, Kind::of(target) == Kind::Terminal, &shown, advance, slot,
        );
        let clipped = !shown.is_empty() && advance > slot;
        (shown, offset, clipped)
    }

    /// `pane` measuring with `measure(text, font_size) -> width`.
    #[cfg(test)]
    fn pane_with(
        &mut self,
        id: u64,
        title: &str,
        slot: f32,
        wide: f32,
        measure: impl FnMut(&str, u8) -> f32,
    ) -> (SharedString, u8, f32, bool) {
        let target = WorkspaceTarget::Pane(id);
        let (shown, size) = self.fit_with(target, title, None, None, wide, measure);
        let (shown, offset, clipped) = self.place(target, title, shown, slot);
        (shown, size, offset, clipped)
    }

    /// `fit_progress` measuring with `measure(text, font_size) -> width`.
    #[cfg(test)]
    fn fit_with(
        &mut self,
        target: WorkspaceTarget,
        title: &str,
        ordinal: Option<&str>,
        progress: Option<i16>,
        budget: f32,
        measure: impl FnMut(&str, u8) -> f32,
    ) -> (SharedString, u8) {
        match self.lookup(target, title, ordinal, progress, budget) {
            Ok(shown) => shown,
            Err(key) => self.refit(target, key, budget, measure),
        }
    }

    /// The target's last fit, else a shared fit of the same content, while
    /// `budget` stays inside its bounds. A miss returns the key to fit.
    fn lookup(
        &mut self,
        target: WorkspaceTarget,
        title: &str,
        ordinal: Option<&str>,
        progress: Option<i16>,
        budget: f32,
    ) -> Result<(SharedString, u8), FitKey> {
        let kind = Kind::of(target);
        if let Some((key, fit)) = self.entries.get(&target)
            && key.is(kind, title, ordinal, progress)
            && fit.bounds.contains(budget)
        {
            return Ok((fit.text.clone(), fit.size));
        }
        let key = FitKey { kind, title: title.to_owned(), ordinal: ordinal.map(str::to_owned), progress };
        match self.shared.get(&key) {
            Some(fit) if fit.bounds.contains(budget) => {
                let fit = fit.clone();
                Ok(self.remember(target, key, fit))
            }
            _ => Err(key),
        }
    }

    fn refit(
        &mut self,
        target: WorkspaceTarget,
        key: FitKey,
        budget: f32,
        measure: impl FnMut(&str, u8) -> f32,
    ) -> (SharedString, u8) {
        let terminal = key.kind != Kind::Browser;
        let fitted = fit_title(&key.title, terminal, key.ordinal.as_deref(), key.progress, budget, measure);
        let fit = Fit { bounds: fitted.bounds, text: fitted.text.into(), size: fitted.size };
        if self.shared.len() >= MAX_SHARED_FITS && !self.shared.contains_key(&key) {
            self.shared.clear();
        }
        self.shared.insert(key.clone(), fit.clone());
        self.remember(target, key, fit)
    }

    fn remember(&mut self, target: WorkspaceTarget, key: FitKey, fit: Fit) -> (SharedString, u8) {
        let shown = (fit.text.clone(), fit.size);
        self.entries.insert(target, (key, fit));
        shown
    }

    /// Forget every fit, as after new fonts load.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.shared.clear();
    }

    pub fn retain(&mut self, state: &Snapshot, panes: &BTreeMap<u64, Value>) {
        let before = self.entries.len();
        self.entries.retain(|target, _| match target {
            WorkspaceTarget::Session(_) => false,
            WorkspaceTarget::Tab(id) => state.tabs.contains_key(id),
            WorkspaceTarget::Pane(id) => panes.contains_key(id),
        });
        // Closed panes and tabs take their titles out of the shared map too.
        if self.entries.len() != before {
            self.shared.clear();
        }
    }
}

/// Reserve the same buttons as the live header, even on a reversing sheet.
pub(super) fn reveal_budget(budget: f32, width: f32, widest: f32, navigation_zoom: f32) -> f32 {
    let header = |width| pane_header::row(width, 1., navigation_zoom)[1];
    budget + (header(widest) - header(width)).max(0.)
}

/// A terminal's progress percentage for its tab title, when it reports one
/// (TerminalTabBar: progress_state not 0 and a value of at least 0).
pub(super) fn tab_progress(progress: &graffitty_terminal_core::progress::Progress) -> Option<i16> {
    (progress.state != 0 && progress.value >= 0).then_some(progress.value)
}

/// The 3 px OSC 9;4 bar under a pane's title: where its fill sits across
/// `width` at `seconds`, and its colour. None hides it.
///
/// Errors fill red and pauses yellow. Busy (state 3) or a missing percentage
/// sweeps a block twice the bar's height wide, at half the bar's width per
/// second.
pub(super) fn progress_fill(state: u8, value: i16, width: f32, height: f32, seconds: f32) -> Option<(f32, f32, u32)> {
    if state == 0 || width <= 0. {
        return None;
    }
    let color = match state { 2 => 0xff8080, 4 => 0xffd078, _ => 0x8ab4f8 };
    if state == 3 || value < 0 {
        let block = width.min(height) * 2.;
        let at = (seconds * (width / 2.)).rem_euclid(width + block) - block;
        let (left, right) = (at.max(0.), (at + block).min(width));
        return Some((left, (right - left).max(0.), color));
    }
    Some((0., width * f32::from(value.clamp(0, 100)) / 100., color))
}

/// PaneProgress drawn over a pane's body at `top`: pane-local 3 px tall, so
/// it scales with the pane. Requests frames while it sweeps.
pub(super) fn progress_bar(progress: &graffitty_terminal_core::progress::Progress, top: f32, width: f32, scale: f32, window: &mut Window) -> Option<Div> {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let seconds = START.get_or_init(std::time::Instant::now).elapsed().as_secs_f32();
    let (x, w, color) = progress_fill(progress.state, progress.value, width / scale.max(0.01), 3., seconds)?;
    if progress.state == 3 || progress.value < 0 {
        window.request_animation_frame();
    }
    Some(div().absolute().left_0().right_0().top(px(top)).h(px(3. * scale)).overflow_hidden()
        .child(div().absolute().top_0().bottom_0().left(px(x * scale)).w(px(w * scale)).bg(rgb(color))))
}

#[cfg(test)]
mod progress_tests {
    use graffitty_terminal_core::progress::Progress;

    #[test]
    fn only_a_known_percentage_reaches_the_tab() {
        let mut progress = Progress::new();
        assert_eq!(super::tab_progress(&progress), None);
        progress.feed(b"\x1b]9;4;1;42\x07");
        assert_eq!(super::tab_progress(&progress), Some(42));
        progress.feed(b"\x1b]9;4;3\x07");
        assert_eq!(super::tab_progress(&progress), None);
    }

    #[test]
    fn pane_bar_fills_by_percentage_and_sweeps_when_busy() {
        use super::progress_fill;
        assert_eq!(progress_fill(0, 50, 200., 3., 0.), None);
        assert_eq!(progress_fill(1, 50, 200., 3., 0.), Some((0., 100., 0x8ab4f8)));
        assert_eq!(progress_fill(2, 120, 200., 3., 0.), Some((0., 200., 0xff8080)));
        assert_eq!(progress_fill(4, 10, 200., 3., 0.), Some((0., 20., 0xffd078)));
        // A 6 px block enters from the left at 100 px/s and wraps after 206 px.
        assert_eq!(progress_fill(3, -1, 200., 3., 0.), Some((0., 0., 0x8ab4f8)));
        assert_eq!(progress_fill(3, 40, 200., 3., 0.5), Some((44., 6., 0x8ab4f8)));
        assert_eq!(progress_fill(1, -1, 200., 3., 2.0625), Some((0., 0.25, 0x8ab4f8)));
    }

    #[test]
    fn osc_progress_states_map_to_expected_fill_colors_sweep_and_clear() {
        use super::{progress_fill, tab_progress};

        let mut progress = Progress::new();
        progress.feed(b"\x1b]9;4;1;45\x07");
        assert_eq!((progress.state, progress.value), (1, 45));
        assert_eq!(tab_progress(&progress), Some(45));
        let steady_0 = progress_fill(progress.state, progress.value, 200., 3., 0.);
        let steady_half = progress_fill(progress.state, progress.value, 200., 3., 0.5);
        assert_eq!(steady_0, Some((0., 90., 0x8ab4f8)));
        assert_eq!(steady_half, steady_0, "known percentage does not sweep");

        progress.feed(b"\x1b]9;4;3\x07");
        assert_eq!((progress.state, progress.value), (3, -1));
        assert_eq!(tab_progress(&progress), None);
        let sweep_a = progress_fill(progress.state, progress.value, 200., 3., 0.5);
        let sweep_b = progress_fill(progress.state, progress.value, 200., 3., 1.0);
        assert_eq!(sweep_a, Some((44., 6., 0x8ab4f8)));
        assert_eq!(sweep_b, Some((94., 6., 0x8ab4f8)));

        progress.feed(b"\x1b]9;4;2;45\x07");
        assert_eq!(progress_fill(progress.state, progress.value, 200., 3., 0.), Some((0., 90., 0xff8080)));
        assert_eq!(progress_fill(2, -1, 200., 3., 0.5), Some((44., 6., 0xff8080)));

        progress.feed(b"\x1b]9;4;4;45\x07");
        assert_eq!(progress_fill(progress.state, progress.value, 200., 3., 0.), Some((0., 90., 0xffd078)));

        progress.feed(b"\x1b]9;4;0\x07");
        assert_eq!((progress.state, progress.value), (0, -1));
        assert_eq!(tab_progress(&progress), None);
        assert_eq!(progress_fill(progress.state, progress.value, 200., 3., 0.5), None);
        assert_eq!(progress_fill(1, 45, 0., 3., 0.), None);
    }

}

#[cfg(test)]
mod fit_tests {
    use super::{Titles, WorkspaceTarget, pane_id, reveal_budget};
    use graffitty_workspace_renderer::fit_title;
    use std::cell::Cell;

    fn width(text: &str, size: u8) -> f32 {
        let factor = f32::from(size) / 20.0;
        text.chars()
            .map(|ch| match ch {
                'i' | 'l' | '/' | '.' | ':' | ' ' => 6.25,
                '…' => 14.5,
                _ => 11.75,
            } * factor)
            .sum()
    }

    #[test]
    fn crowded_tabs_keep_six_letters_but_fall_back_to_the_number_at_five() {
        let mut titles = Titles::default();
        let mut fit = |title: &str, budget| {
            titles.fit_with(WorkspaceTarget::Tab(1), title, Some("1"), None, budget, width)
        };
        let wide = "W".repeat(20);
        let six = width("1: WWWWWW…", 12);
        let five = width("1: WWWWW…", 12);
        for (budget, expected) in [(six, "1: WWWWWW…"), (five, "1"), (six, "1: WWWWWW…")] {
            let (shown, size) = fit(&wide, budget);
            assert_eq!((shown.as_str(), size), (expected, 12));
            assert!(width(&shown, size) <= budget);
        }
        assert_eq!(fit("src", 100.).0.as_str(), "1: src");
        assert_eq!(fit("A", 1.).0.as_str(), "1");

        let narrow = "i".repeat(20);
        let full = format!("1: {narrow}");
        for size in [14, 13, 12, 14] {
            let (shown, actual) = fit(&narrow, width(&full, size));
            assert_eq!((shown.as_str(), actual), (full.as_str(), size));
        }
    }

    #[test]
    fn cached_pane_paths_keep_the_longest_fitting_suffix_in_both_directions() {
        let mut cache = Titles::default();
        let path = "~/AVAWAVA/To/Ty/日本語/한국어/path with spaces";
        let prefixed = format!("user@host:{path}");
        for title in [path, prefixed.as_str()] {
            for step in (0..=960).chain((0..960).rev()) {
                let budget = step as f32 * 0.5;
                // Walk one scalar at a time independently of the binary search.
                let expected = std::iter::once(path.to_owned())
                    .chain(path.char_indices().map(|(i, c)| format!("…{}", &path[i + c.len_utf8()..])))
                    .find(|s| width(s, 20) <= budget)
                    .unwrap_or_default();
                let (shown, size) = cache.fit_with(WorkspaceTarget::Pane(1), title, None, None, budget, width);
                assert_eq!(size, 20);
                assert_eq!(shown.as_str(), expected, "{title} at {budget}");
            }
        }
    }

    #[test]
    fn cached_fits_match_fresh_fits_through_zoom() {
        let browser = pane_id::CHROMIUM_BASE + 1;
        let cases = [
            (WorkspaceTarget::Pane(1), "/Users/Shared/gft/demo/projects/graffitty-client", None, None, true),
            (WorkspaceTarget::Pane(browser), "/Users/Shared/gft/demo/projects/graffitty-client", None, None, false),
            (WorkspaceTarget::Tab(1), "user@host:~/demo/graffitty-client", Some("3"), Some(42), true),
            (WorkspaceTarget::Tab(2), "Build Output", Some("12"), None, true),
        ];
        let mut titles = Titles::default();
        let (measured, uncached) = (Cell::new(0), Cell::new(0));
        let measure = |s: &str, size: u8| {
            measured.set(measured.get() + 1);
            width(s, size)
        };
        let fresh_width = |s: &str, size: u8| {
            uncached.set(uncached.get() + 1);
            width(s, size)
        };
        let budgets: Vec<f32> = (0..=1600).map(|n| n as f32 * 0.37).chain((0..=1600).rev().map(|n| n as f32 * 0.37)).collect();
        for &(target, title, ordinal, progress, terminal) in &cases {
            for &budget in &budgets {
                let shown = titles.fit_with(target, title, ordinal, progress, budget, measure);
                let fresh = fit_title(title, terminal, ordinal, progress, budget, fresh_width);
                assert_eq!((shown.0.as_str(), shown.1), (fresh.text.as_str(), fresh.size), "{title:?} at {budget}");
            }
        }
        assert!(measured.get() * 2 < uncached.get(), "the cache barely helped: {} of {} measures", measured.get(), uncached.get());
    }

    #[test]
    fn panes_with_one_title_shape_it_once_and_tabs_shape_their_own() {
        let title = "/Users/Shared/gft/demo/projects/graffitty-client";
        let measured = Cell::new(0);
        let measure = |s: &str, size: u8| {
            measured.set(measured.get() + 1);
            width(s, size)
        };
        let mut titles = Titles::default();
        let first = titles.fit_with(WorkspaceTarget::Pane(1), title, None, None, 120., measure);
        let shaped = measured.get();
        assert!(shaped > 0);
        assert_eq!(titles.fit_with(WorkspaceTarget::Pane(2), title, None, None, 120.5, measure), first);
        assert_eq!(measured.get(), shaped, "a second pane with the same title reuses the fit");
        titles.fit_with(WorkspaceTarget::Tab(1), title, None, None, 120., measure);
        assert!(measured.get() > shaped, "a tab never reuses a pane's fit");
        titles.clear();
        let before = measured.get();
        titles.fit_with(WorkspaceTarget::Pane(1), title, None, None, 120., measure);
        assert!(measured.get() > before, "clear forgets every fit");
    }

    /// Pane `width` from `from` to `to` over an Expand, as `step_sheet`, and
    /// its title budget: the header row less 2 for the title's inset.
    fn expand_frames(from: f32, to: f32) -> impl Iterator<Item = (f32, f32)> {
        let budget = |width: f32| (super::pane_header::row(width, 1., 1.)[1] - 2. - 220.).max(0.);
        (0..=60).map(move |n| {
            let width = from + (to - from) * n as f32 / 60.;
            (width, budget(width))
        })
    }

    #[test]
    fn expanding_and_restoring_reveal_a_stable_suffix_every_frame() {
        use graffitty_workspace_renderer::pane_title_offset;
        let title = "host@local:~/projects/개발/long-directory-name/illustration/terminal";
        let target = WorkspaceTarget::Pane(1);
        for (from, to) in [(500., 1008.), (1008., 500.), (360., 640.), (640., 360.)] {
            let mut titles = Titles::default();
            let mut last = None;
            for (pane, slot) in expand_frames(from, to) {
                let wide = reveal_budget(slot, pane, from.max(to), 1.);
                let (text, size) = titles.fit_with(target, title, None, None, wide, width);
                let advance = width(&text, size);
                assert_eq!(advance, titles.entries[&target].1.bounds.min);
                let x = pane_title_offset(title, true, &text, advance, slot);
                let edge = x + advance;
                assert!((edge - slot.min(width(graffitty_workspace_renderer::display_title(title), size))).abs() < 0.01);
                if let Some((previous, previous_edge)) = last {
                    assert_eq!(text, previous);
                    assert!(if to > from { edge >= previous_edge } else { edge <= previous_edge });
                }
                last = Some((text, edge));
            }
        }
    }

    /// How many of the name's last glyphs a pane title shows in `slot`. A
    /// leading clip starts after the ellipsis the host paints at the slot's left.
    fn visible_suffix(name: &[char], text: &str, size: u8, offset: f32, slot: f32, clipped: bool) -> usize {
        let lo = if clipped && offset < 0. { width("…", size) } else { 0. };
        let chars: Vec<char> = text.chars().collect();
        let mut pen = offset;
        let mut keys = Vec::new();
        for (i, &ch) in chars.iter().enumerate() {
            let left = pen;
            pen += width(ch.encode_utf8(&mut [0; 4]), size);
            if ch != '…' && pen > lo + 0.01 && left < slot - 0.01 {
                // Glyphs after this one, in the text and in the name.
                let key = chars.len() - 1 - i;
                assert_eq!(name[name.len() - 1 - key], ch, "{text:?} keeps the name's suffix");
                keys.push(key);
            }
        }
        keys.sort_unstable();
        assert!(keys.iter().copied().eq(0..keys.len()), "{text:?} shows one unbroken suffix: {keys:?}");
        keys.len()
    }

    #[test]
    fn a_clipped_path_reveals_its_suffix_by_slot_width_alone() {
        let title = "host@local:~/projects/개발/long-directory-name/illustration/very-long-terminal-workspace-name";
        let name: Vec<char> = graffitty_workspace_renderer::display_title(title).chars().collect();
        let row = |pane: f32| super::pane_header::row(pane, 1., 1.)[1];
        // A hovered header gains its buttons once its row is wide enough, so
        // the slot and the reveal budget change regime mid-motion.
        let reserves: [fn(f32) -> f32; 2] = [|_| 220., |r| if r < 260. { 52. } else { 164. }];
        for reserve in reserves {
            let mut frames = Vec::new();
            for (from, to) in [(200., 1008.), (1008., 200.)] {
                let mut titles = Titles::default();
                // The landing frame ends the motion and fits its slot as usual.
                for n in 0..60 {
                    let pane = from + (to - from) * n as f32 / 60.;
                    let slot = ((row(pane) - reserve(row(pane))).max(0.) - 2.).max(0.);
                    let wide = reveal_budget(slot, pane, 1008., 1.);
                    let (text, size, offset, clipped) = titles.pane_with(1, title, slot, wide, width);
                    if clipped {
                        assert!(offset < 0., "a clipped path puts its ellipsis on the left");
                        let edge = offset + width(&text, size);
                        assert!((edge - slot).abs() < 0.01, "its last glyph stays on the slot's right edge");
                    }
                    frames.push((slot, visible_suffix(&name, &text, size, offset, slot, clipped)));
                }
            }
            // No glyph appears and vanishes again, whichever fit is active.
            for &(slot, shown) in &frames {
                for &(other, more) in &frames {
                    if slot <= other {
                        assert!(shown <= more, "{shown} glyphs in a {slot} slot but {more} in {other}");
                    }
                }
            }
            let mut counts: Vec<usize> = frames.iter().map(|frame| frame.1).collect();
            counts.sort_unstable();
            counts.dedup();
            assert!(counts.len() >= 20, "the reveal moves glyph by glyph: {counts:?}");
        }
    }

    #[test]
    fn either_tile_keeps_its_stationary_edge_through_expand_and_restore() {
        use graffitty_workspace_renderer::pane_title_offset;
        for right in [false, true] {
            for (from, to) in [(360., 640.), (640., 360.)] {
                for (pane, slot) in expand_frames(from, to) {
                    let left = if right { 640. - pane } else { 0. };
                    let x = pane_title_offset("~/very/long/path", true, "…/path", 380., slot);
                    let inset = super::pane_header::row(pane, 1., 1.)[0];
                    let end = left + inset + 2. + x + 380.;
                    if right {
                        assert!((end - (640. - 8. - 220.)).abs() < 0.001);
                    } else {
                        assert!((end - (pane - 8. - 220.)).abs() < 0.001);
                    }
                }
            }
        }
    }

    #[test]
    fn ordinary_titles_and_browser_urls_keep_the_first_glyph_in_place() {
        use graffitty_workspace_renderer::pane_title_offset;
        for (name, terminal) in [("Build log", true), ("/page", false)] {
            assert_eq!(pane_title_offset(name, terminal, name, 150., 40.), 0.);
        }
    }

    /// L18-42: when intentional navigation zoom sits just below the desktop
    /// compact-header threshold (`0.49 < 15 / 30`), driving typing `PaneZoom`
    /// 1.1x across 80 frames (cancelled at frame 40) crosses `0.50` in live
    /// scale both ways while keeping `compact_header`, pane-local header
    /// geometry, and fitted title `(text, size, offset, clipped)` invariant
    /// on every frame.
    #[test]
    fn typing_pane_zoom_across_compact_threshold_preserves_compact_mode_and_title_geometry() {
        use crate::framing::compact_header;
        use crate::typing_pane::{Animation, amount};
        use graffitty_client_config::config::Settings;
        use std::time::{Duration, Instant};

        let mut settings = Settings::default();
        settings.effects = serde_json::from_value(serde_json::json!({
            "terminal": {"typing_pane_zoom": {"scale": 1.1}},
            "behavior": {"idle_after": 10.0, "enter_duration": 0.4, "leave_duration": 0.4}
        }))
        .unwrap();

        let viewport = [1280., 800.];
        let area = [0., 0., 1280., 800.];
        let pane_rect = [644., 0., 636., 800.];
        let title = "/long/path/whose/title/must/remain/stable/during/typing/zoom/project";
        let intentional_zoom = 15.0 / super::pane_header::HEIGHT * 0.98;
        assert!(compact_header(false, intentional_zoom, viewport, pane_rect));

        let [base_left, base_width] = super::pane_header::row(pane_rect[2], intentional_zoom, intentional_zoom);
        let base_local_left = base_left / intentional_zoom;
        let base_budget = (base_width - 2. * intentional_zoom).max(0.);
        let mut titles = Titles::default();
        let baseline = titles.pane_with(2, title, base_budget, base_budget, width);
        assert!(
            baseline.0.starts_with('…') && !baseline.0.is_empty(),
            "long path must truncate at compact zoom: {:?}",
            baseline.0
        );

        let mut zoom = Animation::default();
        zoom.pulse(Some(1), 2, &settings);
        let mut now = Instant::now();
        zoom.advance(Some(1), Some(2), &settings, now);

        let dt = Duration::from_secs_f64(1.0 / 60.0);
        let mut max_scale = intentional_zoom;
        let mut end_scale = intentional_zoom;
        let zoom_amount = amount(&settings);
        for sample in 0..80 {
            if sample == 40 {
                zoom.cancel();
            }
            now += dt;
            zoom.advance(Some(1), Some(2), &settings, now);
            let factor = zoom.visual(2, pane_rect, Some(area), zoom_amount).scale;
            let scale = intentional_zoom * factor;
            max_scale = max_scale.max(scale);
            end_scale = scale;

            let compact = compact_header(false, intentional_zoom, viewport, pane_rect);
            assert!(compact, "frame {sample}: compact mode flipped during typing zoom");
            let [left, header_width] = super::pane_header::row(pane_rect[2], scale, intentional_zoom);
            assert!(
                (header_width - base_width).abs() < 1e-5,
                "frame {sample}: header width drifted {header_width} != {base_width}"
            );
            assert!(
                (left / scale - base_local_left).abs() < 1e-5,
                "frame {sample}: pane-local title origin drifted {} != {base_local_left}",
                left / scale
            );
            assert!(
                (super::pane_header::header_scale(scale, intentional_zoom) - factor).abs() < 1e-5,
                "frame {sample}: header_scale drifted from typing zoom factor"
            );
            let budget = (header_width - 2. * intentional_zoom).max(0.);
            let current = titles.pane_with(2, title, budget, budget, width);
            assert_eq!(
                current, baseline,
                "frame {sample}: title fit/geometry changed during typing zoom"
            );
        }
        assert!(
            max_scale > 0.52 && !compact_header(false, max_scale, viewport, pane_rect),
            "typing zoom must cross the 0.50 compact threshold upward ({max_scale})"
        );
        assert!(
            end_scale < 0.50,
            "cancelled typing zoom must return below the 0.50 compact threshold ({end_scale})"
        );
    }
}
