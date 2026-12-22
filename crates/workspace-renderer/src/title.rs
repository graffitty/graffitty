//! Shorten and fit overflowing titles in logical units using the adapter's font metrics.
use crate::display_title;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitleTrim {
    KeepStart,
    KeepEnd,
    /// Keep the last grapheme visible even when the label must clip it.
    ClipEnd,
}

/// Half-open budget range `[min, max)` over which every `width <= budget`
/// decision taken while fitting a title evaluates identically.
///
/// Any `budget` inside this range follows the exact same decision path —
/// including font-size stepping and binary search in [`shorten_title`] —
/// without assuming width monotonicity (kerning or ligatures are preserved).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BudgetBounds {
    pub min: f32,
    pub max: f32,
}

impl BudgetBounds {
    pub const ALL: Self = Self {
        min: f32::NEG_INFINITY,
        max: f32::INFINITY,
    };

    /// Record the outcome of `width <= budget` and return it.
    ///
    /// A `NaN` width or budget collapses the range to empty so the result is
    /// never reused across budgets.
    pub fn record(&mut self, width: f32, budget: f32) -> bool {
        if width.is_nan() || budget.is_nan() {
            self.min = f32::INFINITY;
            self.max = f32::NEG_INFINITY;
            return false;
        }
        if width <= budget {
            self.min = self.min.max(width);
            true
        } else {
            self.max = self.max.min(width);
            false
        }
    }

    /// True iff `budget` is guaranteed to satisfy every recorded predicate
    /// identically. Returns `false` for `NaN`.
    pub fn contains(self, budget: f32) -> bool {
        self.min <= budget && budget < self.max
    }
}

/// Result of [`fit_title`]: displayed text, chosen font size, and the exact
/// [`BudgetBounds`] over which this decision remains valid.
#[derive(Clone, Debug, PartialEq)]
pub struct FittedTitle {
    pub text: String,
    pub size: u8,
    pub bounds: BudgetBounds,
}

/// Return the displayed text and the number of original graphemes retained.
/// The caller has already measured the full title at the chosen font size.
pub fn shorten_title(
    name: &str,
    prefix: &str,
    trim: TitleTrim,
    mut fits: impl FnMut(&str) -> bool,
) -> (String, usize) {
    let offsets: Vec<_> = name
        .grapheme_indices(true)
        .map(|(i, _)| i)
        .chain(std::iter::once(name.len()))
        .collect();
    let count = offsets.len() - 1;
    let clip = matches!(trim, TitleTrim::ClipEnd);
    if count == 0 || (clip && count == 1) {
        return (format!("{prefix}{name}"), count);
    }
    let mut buf = String::with_capacity(prefix.len() + name.len() + '…'.len_utf8());
    let write_candidate = |buf: &mut String, n: usize| {
        buf.clear();
        buf.push_str(prefix);
        match trim {
            TitleTrim::KeepStart => {
                buf.push_str(&name[..offsets[n]]);
                buf.push('…');
            }
            _ => {
                buf.push('…');
                buf.push_str(&name[offsets[count - n]..]);
            }
        }
    };
    let mut low = usize::from(clip);
    let mut high = count - 1;
    while low < high {
        let mid = (low + high).div_ceil(2);
        write_candidate(&mut buf, mid);
        if fits(&buf) {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    write_candidate(&mut buf, low);
    if !clip && low == 0 && !fits(&buf) {
        return (String::new(), 0);
    }
    (buf, low)
}

/// Fit a pane or tab title within `budget` logical units, returning the chosen
/// text, font size, and the exact [`BudgetBounds`] over which this result stays
/// valid without quantization.
pub fn fit_title(
    title: &str,
    terminal: bool,
    ordinal: Option<&str>,
    progress: Option<i16>,
    budget: f32,
    mut measure: impl FnMut(&str, u8) -> f32,
) -> FittedTitle {
    let name = if terminal { display_title(title) } else { title };
    let path = terminal && name.starts_with(['/', '~']);
    let mut prefix = String::new();
    if let Some(i) = ordinal {
        prefix.push_str(i);
        prefix.push_str(": ");
    }
    if let Some(value) = progress {
        use std::fmt::Write as _;
        let _ = write!(prefix, "{value}% ");
    }
    let mut size = if ordinal.is_some() { 14 } else { 20 };
    let mut text = String::with_capacity(prefix.len() + name.len());
    text.push_str(&prefix);
    text.push_str(name);
    let mut bounds = BudgetBounds::ALL;
    let mut fits = |s: &str, size: u8| bounds.record(measure(s, size), budget);

    let mut full_fits = fits(&text, size);
    while ordinal.is_some() && size > 12 && !full_fits {
        size -= 1;
        full_fits = fits(&text, size);
    }
    if !full_fits && !name.is_empty() {
        let trim = if path {
            TitleTrim::KeepEnd
        } else {
            TitleTrim::KeepStart
        };
        let (shown, retained) = shorten_title(name, &prefix, trim, |candidate| fits(candidate, size));
        text = shown;
        if let Some(n) = ordinal
            && retained <= 5
        {
            text = n.to_owned();
        }
    }
    FittedTitle { text, size, bounds }
}

/// A clipped path keeps its last glyph against the moving right edge.
/// Once the entire path fits, its left edge stays put like an ordinary title.
pub fn pane_title_offset(title: &str, terminal: bool, shown: &str, advance: f32, slot: f32) -> f32 {
    let name = display_title(title);
    if !terminal || !name.starts_with(['/', '~']) || shown.is_empty() {
        return 0.;
    }
    let offset = slot - advance;
    if shown == name { offset.min(0.) } else { offset }
}

/// Fit a path title using [`TitleTrim::ClipEnd`], returning the displayed text
/// and the exact [`BudgetBounds`] over which this result remains valid.
///
/// Strings with at most one Unicode scalar or already fitting within `budget`
/// stay unchanged, matching Godot's `PaneTitleCache::fit_path`.
pub fn fit_path_title(
    title: &str,
    budget: f32,
    mut measure: impl FnMut(&str) -> f32,
) -> (String, BudgetBounds) {
    let mut bounds = BudgetBounds::ALL;
    if title.chars().nth(1).is_none() {
        return (title.to_owned(), bounds);
    }
    if bounds.record(measure(title), budget) {
        return (title.to_owned(), bounds);
    }
    let (shown, _) = shorten_title(title, "", TitleTrim::ClipEnd, |candidate| {
        bounds.record(measure(candidate), budget)
    });
    (shown, bounds)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proportional_width(text: &str, size: u8) -> f32 {
        let factor = f32::from(size) / 20.0;
        text.chars()
            .map(|ch| match ch {
                'i' | 'l' | '/' | '.' | ':' | ' ' => 6.25,
                '…' => 14.5,
                '-' | '_' => 8.0,
                _ => 11.75,
            } * factor)
            .sum()
    }

    #[test]
    fn keeps_prefix_and_whole_graphemes() {
        let fits = |s: &str| s.graphemes(true).count() <= 6;
        assert_eq!(
            shorten_title("/a/👩‍💻b", "1: ", TitleTrim::KeepEnd, fits),
            ("1: …👩‍💻b".into(), 2)
        );
        assert_eq!(
            shorten_title("e\u{301}ditor", "1: ", TitleTrim::KeepStart, fits),
            ("1: e\u{301}d…".into(), 2)
        );
    }

    #[test]
    fn narrow_labels_respect_clipping_policy() {
        assert_eq!(
            shorten_title("/a", "", TitleTrim::ClipEnd, |_| false),
            ("…a".into(), 1)
        );
        assert_eq!(
            shorten_title("/", "", TitleTrim::ClipEnd, |_| false),
            ("/".into(), 1)
        );
        assert_eq!(
            shorten_title("/a", "", TitleTrim::KeepEnd, |_| false),
            (String::new(), 0)
        );
    }

    #[test]
    fn budget_bounds_match_uncached_fit_across_exact_boundaries_and_edge_cases() {
        let cases: &[(&str, bool, Option<&str>, Option<i16>)] = &[
            ("/Users/Shared/gft/demo/projects/graffitty-client", true, None, None),
            ("user@host:~/project/graffitty-gpui", true, None, None),
            ("user@host:~/project/graffitty-gpui", false, None, None),
            ("Long Editor Window Title With Spaces", true, None, None),
            ("/a/👩‍💻b/e\u{301}ditor", true, None, None),
            ("", true, None, None),
            ("/Users/dev/project/graffitty-gpui", true, Some("3"), Some(42)),
            ("Build Output", true, Some("12"), None),
            ("", true, Some("7"), Some(100)),
        ];

        for &(title, terminal, ordinal, progress) in cases {
            let mut cached: Option<FittedTitle> = None;
            let mut budgets: Vec<f32> = vec![-5.0, 0.0, 0.01, f32::NAN, f32::INFINITY];
            for step in 0..=400 {
                budgets.push(step as f32 * 1.5);
            }
            for &budget in &budgets {
                let fresh = fit_title(title, terminal, ordinal, progress, budget, proportional_width);
                if let Some(prev) = &cached
                    && prev.bounds.contains(budget)
                {
                    assert_eq!(
                        (&prev.text, prev.size),
                        (&fresh.text, fresh.size),
                        "stale hit for ({title:?}, {terminal}, {ordinal:?}, {progress:?}) at budget={budget}, bounds={:?}",
                        prev.bounds,
                    );
                } else {
                    // Also probe the exact recorded boundaries of `fresh.bounds`.
                    for edge in [
                        fresh.bounds.min,
                        fresh.bounds.min - 1e-3,
                        fresh.bounds.max - 1e-3,
                        fresh.bounds.max,
                    ] {
                        if edge.is_finite() && fresh.bounds.contains(edge) {
                            let check = fit_title(title, terminal, ordinal, progress, edge, proportional_width);
                            assert_eq!(
                                (&fresh.text, fresh.size),
                                (&check.text, check.size),
                                "boundary mismatch at edge={edge} for {title:?}, bounds={:?}",
                                fresh.bounds,
                            );
                        }
                    }
                    cached = Some(fresh);
                }
            }
            assert!(!BudgetBounds::ALL.contains(f32::NAN));
            let mut nan_bounds = BudgetBounds::ALL;
            assert!(!nan_bounds.record(f32::NAN, 100.0));
            assert!(!nan_bounds.contains(100.0));
        }
    }

    #[test]
    fn budget_bounds_stay_exact_under_non_monotonic_font_metrics() {
        // Adversarial ligature: a 7-char candidate measures narrower than a 6-char one.
        let non_monotonic = |s: &str, size: u8| -> f32 {
            let base = proportional_width(s, size);
            if s.ends_with("fi-gpui") {
                base - 25.0
            } else {
                base
            }
        };
        let title = "/repo/affi-gpui";
        for step in 0..=300 {
            let budget = step as f32 * 0.75;
            let fitted = fit_title(title, true, None, None, budget, non_monotonic);
            for delta in [-5.0, -0.5, -1e-4, 0.0, 1e-4, 0.5, 5.0] {
                let probe = budget + delta;
                if fitted.bounds.contains(probe) {
                    let exact = fit_title(title, true, None, None, probe, non_monotonic);
                    assert_eq!(
                        (&fitted.text, fitted.size),
                        (&exact.text, exact.size),
                        "non-monotonic mismatch: budget={budget}, probe={probe}, bounds={:?}",
                        fitted.bounds,
                    );
                }
            }
        }
    }

    #[test]
    fn moving_zoom_reuses_exact_interval_with_zero_drift() {
        let title = "/Users/Shared/gft/demo/projects/graffitty-client";
        let fit = 0.18_f32;
        let mut uncached_measures = 0usize;
        let mut cached_measures = 0usize;
        let mut cached: Option<FittedTitle> = None;

        for tick in 0..60 {
            let zoom = fit * (0.9 + 0.1 * (tick as f32 * 0.15).cos());
            let budget = ((530.0 - 16.0) * zoom - 2.0 * zoom).max(0.0);

            let expected = fit_title(title, true, None, None, budget, |s, sz| {
                uncached_measures += 1;
                proportional_width(s, sz)
            });
            let actual = if let Some(prev) = &cached
                && prev.bounds.contains(budget)
            {
                prev.clone()
            } else {
                let next = fit_title(title, true, None, None, budget, |s, sz| {
                    cached_measures += 1;
                    proportional_width(s, sz)
                });
                cached = Some(next.clone());
                next
            };
            assert_eq!((&actual.text, actual.size), (&expected.text, expected.size), "tick {tick}");
        }

        assert!(
            cached_measures * 5 < uncached_measures,
            "expected >80% measurement reduction, got {cached_measures} vs {uncached_measures}"
        );
    }

    #[test]
    fn fit_path_title_bounds_match_uncached_across_zoom_and_boundaries() {
        let cases = [
            "/",
            "~",
            "/a",
            "~/project/graffitty",
            "/Users/Shared/gft/demo/projects/graffitty-client",
            "~/AVAWAVA/To/Ty/日本語/한국어/path with spaces",
        ];
        for title in cases {
            let mut cached: Option<(String, BudgetBounds)> = None;
            for step in 0..=400 {
                let budget = step as f32 * 1.5;
                let (expected, expected_bounds) =
                    fit_path_title(title, budget, |s| proportional_width(s, 20));
                if let Some((prev_text, prev_bounds)) = &cached
                    && prev_bounds.contains(budget)
                {
                    assert_eq!(
                        prev_text, &expected,
                        "stale path hit for {title:?} at budget={budget}, bounds={prev_bounds:?}"
                    );
                } else {
                    for edge in [
                        expected_bounds.min,
                        expected_bounds.min - 1e-3,
                        expected_bounds.max - 1e-3,
                        expected_bounds.max,
                    ] {
                        if edge.is_finite() && expected_bounds.contains(edge) {
                            let (check, _) =
                                fit_path_title(title, edge, |s| proportional_width(s, 20));
                            assert_eq!(
                                expected, check,
                                "path boundary mismatch at edge={edge} for {title:?}, bounds={expected_bounds:?}"
                            );
                        }
                    }
                    cached = Some((expected, expected_bounds));
                }
            }
        }

        // Verify 60-tick moving zoom matches uncached on every tick with >80% fewer probes.
        let title = "/Users/Shared/gft/demo/projects/graffitty-client";
        let fit = 0.18_f32;
        let (mut uncached_measures, mut cached_measures) = (0usize, 0usize);
        let mut cached: Option<(String, BudgetBounds)> = None;
        for tick in 0..60 {
            let zoom = fit * (0.9 + 0.1 * (tick as f32 * 0.15).cos());
            let budget = ((530.0 - 16.0) * zoom - 2.0 * zoom).max(0.0);
            let (expected, _) = fit_path_title(title, budget, |s| {
                uncached_measures += 1;
                proportional_width(s, 20)
            });
            let actual = if let Some((text, bounds)) = &cached
                && bounds.contains(budget)
            {
                text.clone()
            } else {
                let (text, bounds) = fit_path_title(title, budget, |s| {
                    cached_measures += 1;
                    proportional_width(s, 20)
                });
                cached = Some((text.clone(), bounds));
                text
            };
            assert_eq!(actual, expected, "tick {tick}");
        }
        assert!(
            cached_measures * 5 < uncached_measures,
            "expected >80% path measurement reduction, got {cached_measures} vs {uncached_measures}"
        );
    }

    #[test]
    fn fit_title_keeps_short_trims_long_preserves_path_suffix_and_falls_back_to_ordinal() {
        let short = fit_title("build", true, Some("1"), None, 1000.0, proportional_width);
        assert_eq!((short.text.as_str(), short.size), ("1: build", 14));

        let title = "Investigating Android app lag and crash via adb - playwright";
        let budget = proportional_width("1: Investigating Android", 12);
        let trimmed = fit_title(title, true, Some("1"), None, budget, proportional_width);
        assert!(
            trimmed.text.starts_with("1: Investigating") && trimmed.text.ends_with('…'),
            "{}",
            trimmed.text
        );
        assert!(proportional_width(&trimmed.text, trimmed.size) <= budget);

        let wider = fit_title(title, true, Some("1"), None, budget + 60.0, proportional_width);
        assert!(wider.text.chars().count() > trimmed.text.chars().count());
        assert!(proportional_width(&wider.text, wider.size) <= budget + 60.0);

        let path = fit_title(
            "/Users/Shared/gft/demo/project/graffitty-dev",
            true,
            Some("2"),
            None,
            budget,
            proportional_width,
        );
        assert!(
            path.text.starts_with("2: …") && path.text.ends_with("tty-dev"),
            "{}",
            path.text
        );
        assert!(proportional_width(&path.text, path.size) <= budget);

        let tiny = fit_title(title, true, Some("3"), None, 10.0, proportional_width);
        assert_eq!(tiny.text, "3");
    }
}
