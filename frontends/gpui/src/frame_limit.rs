//! `[window] max_fps` and `inactive_max_fps` (Godot's
//! TerminalApplication.update_frame_limit): an unfocused window drops to the
//! inactive rate, bounded by max_fps; recent pointer input keeps full rate.
use graffitty_client_config::config::WindowSection;
use std::time::Duration;

/// Godot's defaults.
const MAX_FPS: i64 = 120;
const INACTIVE_MAX_FPS: i64 = 30;

/// The window's (frame cap, inactive frame cap) as minimum frame intervals.
pub(crate) fn intervals(window: Option<&WindowSection>) -> (Duration, Duration) {
    // Godot's WindowSettings.validate: each between 1 and 240.
    let rate = |value: Option<i64>, default| value.filter(|fps| (1..=240).contains(fps)).unwrap_or(default);
    let max = rate(window.and_then(|w| w.max_fps), MAX_FPS);
    let inactive = rate(window.and_then(|w| w.inactive_max_fps), INACTIVE_MAX_FPS).min(max);
    let interval = |fps: i64| Duration::from_secs_f64(1. / fps as f64);
    (interval(max), interval(inactive))
}

/// Per-window GPUI `FramePacer` intervals. On iOS, `IosFramePacer` +
/// `CADisplayLink` enforce the active `max_fps` cap via
/// `gpui_mobile::ios::ffi::set_frame_intervals`, so the window's active
/// interval stays unset to avoid double-filtering.
#[cfg_attr(not(any(target_os = "ios", target_os = "android", test)), allow(dead_code))]
pub(crate) fn window_intervals(
    window: Option<&WindowSection>,
    ios: bool,
) -> (Option<Duration>, Option<Duration>) {
    let (active, inactive) = intervals(window);
    (if ios { None } else { Some(active) }, Some(inactive))
}

#[cfg_attr(not(any(target_os = "ios", target_os = "android", test)), allow(dead_code))]
fn apply_with(
    window: Option<&WindowSection>,
    ios: bool,
    set_window: impl FnOnce(Option<Duration>, Option<Duration>),
    set_platform: impl FnOnce(Duration, Duration),
) -> (Duration, Duration) {
    let (active, inactive) = intervals(window);
    let (win_active, win_inactive) = window_intervals(window, ios);
    set_window(win_active, win_inactive);
    set_platform(active, inactive);
    (active, inactive)
}

/// Applies `window`'s frame intervals to both `win` and the mobile platform
/// frame pacer, respecting iOS's non-double-filtering split.
#[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
pub(crate) fn apply_window(
    win: &gpui::Window,
    window: Option<&WindowSection>,
) -> (Duration, Duration) {
    apply_with(
        window,
        cfg!(target_os = "ios"),
        |active, inactive| win.set_frame_intervals(active, inactive),
        |_active, _inactive| {
            #[cfg(target_os = "ios")]
            gpui_mobile::ios::ffi::set_frame_intervals(Some(_active), Some(_inactive));
            #[cfg(target_os = "android")]
            gpui_mobile::android::window::set_frame_intervals(Some(_active), Some(_inactive));
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use graffitty_client_config::config::WindowSection;

    #[test]
    fn inactive_rate_never_exceeds_max_fps() {
        let fps = |(max, inactive): (Duration, Duration)| ((1. / max.as_secs_f64()).round() as i64, (1. / inactive.as_secs_f64()).round() as i64);
        assert_eq!(fps(intervals(None)), (120, 30));
        let window = WindowSection { max_fps: Some(20), inactive_max_fps: Some(60), ..Default::default() };
        assert_eq!(fps(intervals(Some(&window))), (20, 20));
        let invalid = WindowSection { max_fps: Some(0), inactive_max_fps: Some(500), ..Default::default() };
        assert_eq!(fps(intervals(Some(&invalid))), (120, 30));
    }

    #[test]
    fn ios_window_intervals_omit_active_cap_while_android_keeps_both() {
        let cfg = WindowSection { max_fps: Some(60), inactive_max_fps: Some(20), ..Default::default() };
        let (active, inactive) = intervals(Some(&cfg));
        assert_eq!(window_intervals(Some(&cfg), true), (None, Some(inactive)));
        assert_eq!(window_intervals(Some(&cfg), false), (Some(active), Some(inactive)));

        let clamped = WindowSection { max_fps: Some(15), inactive_max_fps: Some(30), ..Default::default() };
        let (c_active, c_inactive) = intervals(Some(&clamped));
        assert_eq!(c_active, c_inactive);
        assert_eq!(window_intervals(Some(&clamped), true), (None, Some(c_inactive)));
        assert_eq!(window_intervals(Some(&clamped), false), (Some(c_active), Some(c_inactive)));
    }

    #[test]
    fn mobile_chooser_return_restores_user_frame_intervals_after_session_override() {
        let user_custom = WindowSection { max_fps: Some(90), inactive_max_fps: Some(25), ..Default::default() };
        let session_override = WindowSection { max_fps: Some(45), inactive_max_fps: Some(15), ..Default::default() };

        for ios in [true, false] {
            for user_window in [None, Some(user_custom.clone())] {
                let mut platform_cap = None;
                let mut chooser_cap = (None, None);
                let mut session_cap = (None, None);

                let expected_user = intervals(user_window.as_ref());
                let expected_session = intervals(Some(&session_override));
                let expect_win = |pair: (Duration, Duration)| {
                    (if ios { None } else { Some(pair.0) }, Some(pair.1))
                };

                // 1. Launch on Chooser with user's global [window].
                apply_with(
                    user_window.as_ref(),
                    ios,
                    |a, i| chooser_cap = (a, i),
                    |a, i| platform_cap = Some((a, i)),
                );
                assert_eq!(platform_cap, Some(expected_user));
                assert_eq!(chooser_cap, expect_win(expected_user));

                // 2. Enter a session whose world overrides [window] frame intervals.
                apply_with(
                    Some(&session_override),
                    ios,
                    |a, i| session_cap = (a, i),
                    |a, i| platform_cap = Some((a, i)),
                );
                assert_eq!(platform_cap, Some(expected_session));
                assert_eq!(session_cap, expect_win(expected_session));

                // 3. Return to Chooser: mobile platform pacer and Chooser window restore user intervals.
                apply_with(
                    user_window.as_ref(),
                    ios,
                    |a, i| chooser_cap = (a, i),
                    |a, i| platform_cap = Some((a, i)),
                );
                assert_eq!(platform_cap, Some(expected_user));
                assert_eq!(chooser_cap, expect_win(expected_user));

                // 4. Re-enter the existing session: session world intervals re-apply.
                apply_with(
                    Some(&session_override),
                    ios,
                    |a, i| session_cap = (a, i),
                    |a, i| platform_cap = Some((a, i)),
                );
                assert_eq!(platform_cap, Some(expected_session));
                assert_eq!(session_cap, expect_win(expected_session));
            }
        }
    }
}
