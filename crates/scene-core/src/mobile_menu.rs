//! The floating `⋯` menu (MobileMenu): a pill that expands into a bar of
//! app-menu icons with a collapse button, without reserving a menu-bar row.

use std::time::Duration;

/// The collapsed pill's width.
pub const COLLAPSED_WIDTH: f32 = 60.;
/// The bar's height: a full 44 pt touch target.
pub const HEIGHT: f32 = 44.;
/// One icon button (and the collapse button): a 44 pt square.
pub const ICON: f32 = 44.;
/// The bar's inner margin on each side.
pub const PAD: f32 = 8.;
/// Room for the margins, the collapse button and the 4 pt gap before it.
const CHROME: f32 = 2. * PAD + ICON + 4.;
/// Screen width left free beside the expanded bar.
const SCREEN_MARGIN: f32 = 24.;
/// Expanding or collapsing takes this long, eased (cubic out).
pub const EXPAND: Duration = Duration::from_millis(240);

/// The expanded bar's width for `groups` icons on a screen `available`
/// wide: every icon if it fits, never under the collapsed pill.
pub fn full_width(groups: usize, available: f32) -> f32 {
    (groups as f32 * ICON + CHROME).min((available - SCREEN_MARGIN).max(COLLAPSED_WIDTH))
}

/// The bar's width at `progress` (0 collapsed, 1 expanded) toward `full`.
pub fn width(full: f32, progress: f32) -> f32 {
    COLLAPSED_WIDTH + (full - COLLAPSED_WIDTH) * progress
}

/// The expanded row inside the margins: icons, gap and collapse button.
pub fn row_width(full: f32) -> f32 {
    full - 2. * PAD
}

/// The scrolling icon strip on a bar `full` wide, between the margin and
/// the collapse button.
pub fn icons_width(full: f32) -> f32 {
    (full - 2. * PAD - ICON).max(0.)
}

/// Expansion progress `elapsed` into a move from `from` toward `target`
/// (0 or 1), eased cubic out, as Godot's TRANS_CUBIC / EASE_OUT tween.
pub fn progress(from: f32, target: f32, elapsed: Duration) -> f32 {
    let t = (elapsed.as_secs_f32() / EXPAND.as_secs_f32()).min(1.);
    from + (target - from) * (1. - (1. - t).powi(3))
}

/// The bar is still widening or narrowing `elapsed` into a move.
pub fn moving(elapsed: Duration) -> bool {
    elapsed < EXPAND
}

/// MobileMenu.reflow: the bar's size now, and its row's width.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reflow {
    pub full: f32,
    pub width: f32,
    pub row: f32,
}

pub fn reflow(groups: usize, available: f32, progress: f32) -> Reflow {
    let full = full_width(groups, available);
    Reflow { full, width: width(full, progress), row: row_width(full) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(millis: u64) -> Duration {
        Duration::from_millis(millis)
    }

    #[test]
    fn the_expanded_bar_fits_its_icons_and_the_screen() {
        assert_eq!(full_width(5, 800.), 5. * 44. + 64., "every icon, the collapse button and margins");
        assert_eq!(full_width(5, 200.), 176., "no wider than the screen less 24");
        assert_eq!(full_width(5, 40.), COLLAPSED_WIDTH, "never under the collapsed pill");
        assert_eq!(full_width(0, 800.), 64.);
        // A phone in portrait and landscape.
        assert_eq!(full_width(5, 390.), 284.);
        assert_eq!(full_width(9, 390.), 366.);
    }

    #[test]
    fn reflow_follows_progress_between_pill_and_bar() {
        let collapsed = reflow(5, 800., 0.);
        assert_eq!((collapsed.full, collapsed.width, collapsed.row), (284., 60., 268.));
        let expanded = reflow(5, 800., 1.);
        assert_eq!((expanded.full, expanded.row, HEIGHT), (284., 268., 44.));
        assert_eq!(reflow(5, 40., 1.).width, 60.);
        assert_eq!(reflow(5, 800., 1.).width, 284.);
        assert_eq!(reflow(5, 800., 0.5).width, 172.);
        assert_eq!(reflow(5, 200., 1.).width, 176.);
        assert_eq!(icons_width(284.), 224.);
        assert_eq!(icons_width(40.), 0.);
    }

    #[test]
    fn expansion_eases_out_over_240_ms() {
        assert_eq!(progress(0., 1., ms(0)), 0.);
        let half = progress(0., 1., ms(120));
        assert!((half - 0.875).abs() < 1e-6, "cubic out is 7/8 done halfway: {half}");
        assert_eq!(progress(0., 1., ms(240)), 1.);
        assert_eq!(progress(0., 1., ms(900)), 1.);
        // Reversing mid-move starts from where the bar is.
        assert_eq!(progress(0.6, 0., ms(0)), 0.6);
        assert_eq!(progress(0.6, 0., ms(240)), 0.);
        assert!(moving(ms(239)));
        assert!(!moving(ms(240)));
    }
}
