//! `TabTransition2D.set_progress` fades outside depth mode (Fly Away and In,
//! dust): pane backings and the captured graph (wires, owner links, sockets).
//!
//! `progress` is the layer's own clock: 0 assembled, 1 scattered. A departure
//! runs 0 -> 1; an arrival runs 1 -> 0 (`1 - arrive`), so both fades happen
//! while the layer is within the last 30% of being assembled.


/// Push/Pull and retirement ease with zero velocity and acceleration at both
/// ends. Evaluate the nearer half to avoid cancellation just before landing.
pub fn phase(progress: f64) -> f64 {
    let t = progress.clamp(0., 1.);
    let x = t.min(1. - t);
    let y = x * x * x * (10. + x * (6. * x - 15.));
    if t <= 0.5 { y } else { 1. - y }
}

/// GPUI treats exactly one as the signal to release the outgoing view.
pub fn phase_f32(progress: f32) -> f32 {
    let value = phase(f64::from(progress)) as f32;
    if progress < 1. { value.min(1_f32.next_down()) } else { value }
}

/// `CellShatter.BACKING_FLIGHT_FRACTION`: the share of `progress` over which
/// backings and the graph fade.
pub const BACKING_FLIGHT: f32 = 0.3;

/// How far the pane backings have flown: 0 in place, 1 gone.
pub fn backing_flight(progress: f32) -> f32 {
    crate::depth_blur::smoothstep(0., BACKING_FLIGHT, progress)
}

/// Outgoing panels fade from rest after the capture frame. Incoming panels
/// keep the original curve, including a mid-flight reversal.
pub fn departure_backing(progress: f32) -> f32 {
    // Match the camera easing. Zero initial acceleration keeps the first
    // moving frame close to the live surface even on slow GPUs.
    phase_f32(progress / BACKING_FLIGHT)
}

/// Backings and border panels shrink by this share of their size as they fly.
pub const BACKING_SHRINK: f32 = 0.06;

/// Scale of the pane backings and border panels about their own centres.
pub fn backing_scale(progress: f32) -> f32 {
    1.0 - BACKING_SHRINK * backing_flight(progress)
}

/// Opacity of the captured graph layers (`graph_layer` groups). They never
/// fly or scale on their own; they fade with the pane backings.
pub fn graph_alpha(progress: f32) -> f32 {
    1.0 - backing_flight(progress)
}

/// An arrival's `progress` from its landing fraction (0 waiting, 1 landed).
pub fn arrival_progress(arrive: f32) -> f32 {
    1.0 - arrive.clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_pull_never_reverses_or_releases_before_the_last_tick() {
        let mut previous = 0.;
        for micros in 0..420_000 {
            let t = std::time::Duration::from_micros(micros).as_secs_f32() / 0.42;
            let current = phase_f32(t);
            assert!((previous..1.).contains(&current), "at {micros} microseconds");
            previous = current;
        }
        assert_eq!(phase_f32(1.), 1.);
        assert_eq!(phase_f32(2.), 1.);
        assert_eq!(phase_f32(-1.), 0.);
        assert_eq!(phase(0.5), 0.5);
        assert_eq!(phase(0.25), 1. - phase(0.75));
    }

    #[test]
    fn first_moving_frame_keeps_the_terminal_color() {
        // A 30 Hz frame in a 1.5 second departure, over black.
        let progress = (1. / 30.) / 1.5;
        assert_eq!(departure_backing(0.), 0.);
        assert!(255. * departure_backing(progress) < 1.);
    }

    #[test]
    fn graph_fades_with_the_backings_over_the_first_thirty_percent() {
        for progress in [0.0_f32, 0.05, 0.1, 0.15, 0.2, 0.3, 0.5, 1.0] {
            assert!((graph_alpha(progress) + backing_flight(progress) - 1.0).abs() < 1e-6);
        }
        assert_eq!(graph_alpha(0.0), 1.0);
        assert!((graph_alpha(0.15) - 0.5).abs() < 1e-6, "midpoint of the backing fade");
        assert_eq!(graph_alpha(BACKING_FLIGHT), 0.0);
        assert_eq!(graph_alpha(1.0), 0.0);
        assert_eq!(backing_scale(0.0), 1.0);
        assert!((backing_scale(0.15) - 0.97).abs() < 1e-6);
        assert!((backing_scale(1.0) - 0.94).abs() < 1e-6);
        let samples: Vec<f32> = (0..=30).map(|i| graph_alpha(i as f32 / 100.0)).collect();
        assert!(samples.windows(2).all(|w| w[1] <= w[0]), "monotone fade");
    }

    /// Godot's arrival (`Flat2DWorld._update_transition_2d`): progress =
    /// 1 - (t - arrive_at) / duration, clamped. Invisible until the last 30%,
    /// half way at the last 15%, whole once landed.
    #[test]
    fn arriving_graph_appears_over_the_last_thirty_percent() {
        let alpha = |arrive: f32| graph_alpha(arrival_progress(arrive));
        for arrive in [-1.0_f32, 0.0, 0.3, 0.7] {
            assert_eq!(alpha(arrive), 0.0, "arrive {arrive}");
        }
        assert!(alpha(0.71) > 0.0);
        assert!((alpha(0.85) - 0.5).abs() < 1e-5);
        assert_eq!(alpha(1.0), 1.0);
        assert_eq!(alpha(2.0), 1.0);
    }
}
