//! Timing for frontends that continue the native launch artwork over the home screen.

use std::time::Duration;

/// Start the clock on the first complete frame so loading time never eats into the fade.
pub fn cover_opacity(elapsed: Duration) -> f32 {
    const FADE: Duration = Duration::from_millis(350);
    (1.0 - elapsed.as_secs_f32() / FADE.as_secs_f32()).max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cover_fades_from_the_first_complete_frame_and_stays_hidden() {
        assert_eq!(cover_opacity(Duration::ZERO), 1.0);
        assert_eq!(cover_opacity(Duration::from_millis(175)), 0.5);
        assert_eq!(cover_opacity(Duration::from_millis(350)), 0.0);
        assert_eq!(cover_opacity(Duration::MAX), 0.0);
    }
}
