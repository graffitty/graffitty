//! CPU motion for flying terminal pieces and interrupted session arrivals.
//! Keep the Godot scatter shader in sync with these curves.

use crate::depth_blur::smoothstep;

/// Match FlightOverlay3D's mobile pixel budget. The source sheet and the
/// projected bounds stay at their original resolution.
pub fn overlay_size(size: [u32; 2], mobile: bool) -> [u32; 2] {
    let [w, h] = size.map(|n| n.max(1));
    let area = f64::from(w) * f64::from(h);
    if !mobile || area <= 1_500_000. {
        return [w, h];
    }
    let scale = (1_500_000. / area).sqrt();
    [w, h].map(|n| (f64::from(n) * scale).round().max(1.) as u32)
}

#[test]
fn flight_target_keeps_its_aspect_and_only_downsamples_large_mobile_layers() {
    assert_eq!(overlay_size([1920, 1080], false), [1920, 1080]);
    assert_eq!(overlay_size([2560, 1440], false), [2560, 1440]);
    assert_eq!(overlay_size([2000, 1500], false), [2000, 1500]);
    assert_eq!(overlay_size([800, 1200], true), [800, 1200]);
    assert_eq!(overlay_size([1000, 1000], true), [1000, 1000]);
    assert_eq!(overlay_size([1000, 1500], true), [1000, 1500]);
    assert_eq!(overlay_size([2000, 3000], true), [1000, 1500]);
    assert_eq!(overlay_size([3000, 2000], true), [1500, 1000]);
    assert_eq!(overlay_size([0, 0], true), [1, 1]);
    // Non-square and foldable mobile targets stay within the 1.5M pixel budget + rounding slack and < 0.01 aspect error.
    for size in [[2000, 1500], [1968, 2184]] {
        let capped = overlay_size(size, true);
        let area = u64::from(capped[0]) * u64::from(capped[1]);
        assert!(area <= 1_500_000 + u64::from(capped[0]) + u64::from(capped[1]), "{size:?} -> {capped:?}: {area}");
        assert!(area as f64 <= 1_500_000. * 1.02, "{size:?} -> {capped:?}: {area}");
        assert!(
            (capped[0] as f64 / capped[1] as f64 - size[0] as f64 / size[1] as f64).abs() < 0.01,
            "{size:?} -> {capped:?}",
        );
    }
}

/// Split detail across overlapping captures. The grid still covers every tile
/// even when the minimum subdivision exceeds the requested particle count.
pub fn dust_per_pane(configured: usize, visible: usize, mobile: bool) -> usize {
    let total = if mobile { configured.min(4096) } else { configured };
    (total / 2 / visible.max(1)).max(1)
}

/// SwitchTimeline: Fly Away's departure lasts TAB_FX_LEAVE.
pub const DEPARTURE: f32 = 1.5;
/// Three cohorts: 20% now, 60% at 167 ms, 20% at 333 ms.
pub fn release(rank: f32) -> f32 {
    if rank < 0.2 {
        0.
    } else if rank < 0.8 {
        1. / 6.
    } else {
        1. / 3.
    }
}

/// Starts at 20% speed and reaches cruise over 150 ms.
pub fn departure(elapsed: f32) -> f32 {
    let t = elapsed.clamp(0., 1.1);
    let u = (t / 0.15).min(1.);
    let distance = 0.15 * (u * u * u - 0.5 * u * u * u * u) + (t - 0.15).max(0.);
    (0.2 * t + 0.8 * distance) / 1.04
}

/// Where `rank` sits inside its cohort, in [-0.5, 0.5]. Ranks are shuffled
/// within a cohort, so this is a fixed per-piece spread.
pub fn cohort_spread(rank: f32) -> f32 {
    let (start, width) = if rank < 0.2 {
        (0., 0.2)
    } else if rank < 0.8 {
        (0.2, 0.6)
    } else {
        (0.8, 0.2)
    };
    ((rank - start) / width).clamp(0., 1.) - 0.5
}

/// Largest lead or lag inside a cohort, mid-flight: one release gap, so
/// neighbouring cohorts meet in depth instead of flying as three sheets.
pub const SPREAD: f32 = 1. / 6.;

/// A piece's own time along a flight of `length` seconds. It keeps the
/// start, the end and their speeds; mid-flight it leads or lags by up to
/// `SPREAD / 2`. Monotonic for any flight longer than 0.26 s.
pub fn paced(t: f32, length: f32, rank: f32) -> f32 {
    let x = (t / length).clamp(0., 1.);
    let bump = 16. * x * x * (1. - x) * (1. - x);
    t + cohort_spread(rank) * SPREAD * bump
}

/// Departure flights end where `departure` clamps.
const DEPARTURE_FLIGHT: f32 = 1.1;

/// `scatter_clock` for a departure; `progress` is elapsed / DEPARTURE.
pub fn clock(progress: f32, rank: f32) -> f32 {
    departure(paced(progress * DEPARTURE - release(rank), DEPARTURE_FLIGHT, rank))
}

/// ScatterMotion.ARRIVAL_FLIGHT: each arrival group's flight.
pub const ARRIVAL_FLIGHT: f32 = 1.2;
/// ScatterMotion.ARRIVAL: the last group lands 333 ms after the first.
pub const ARRIVAL: f32 = ARRIVAL_FLIGHT + 1. / 3.;

/// `scatter_clock` for an arrival: `phase` runs from 1 (far) to 0 (landed);
/// each group cruises in at the departure's pace and eases to rest over 300 ms.
pub fn arrival(phase: f32, rank: f32) -> f32 {
    let elapsed = (1. - phase.clamp(0., 1.)) * ARRIVAL;
    let remaining = (ARRIVAL_FLIGHT - elapsed + release(rank)).clamp(0., ARRIVAL_FLIGHT);
    let remaining = paced(remaining, ARRIVAL_FLIGHT, rank);
    let u = (remaining / 0.3).min(1.);
    let distance = 0.3 * (u * u * u - 0.5 * u * u * u * u) + (remaining - 0.3).max(0.);
    distance / (ARRIVAL_FLIGHT - 0.15)
}

/// ScatterMotion.retire_pose: an interrupted arrival keeps its velocity, then
/// turns toward the departure's speed, without crossing the pane.
pub fn retire_pose(position: f32, velocity: f32, elapsed: f32) -> f32 {
    let response = (position.max(1e-6) / (-velocity).max(1e-6) * 0.5).min(0.1);
    let carried = response * (1. - (-elapsed.max(0.) / response).exp());
    position + velocity * carried + (elapsed - carried) / 1.04
}

/// Interrupted backings, outlines and connections carry the arrival velocity
/// together, independent of the staggered release times of individual letters.
pub fn retire_progress(phase: f32, elapsed: f32) -> f32 {
    retire_pose(phase, -1. / ARRIVAL, elapsed).clamp(0., 1.)
}

/// ScatterMotion.retire_flight: the arrival at `phase`, `elapsed` seconds
/// after a switch interrupted it.
pub fn retire_flight(phase: f32, rank: f32, elapsed: f32) -> f32 {
    let position = arrival(phase, rank);
    let velocity = (arrival((phase - 1e-4).clamp(0., 1.), rank)
        - arrival((phase + 1e-4).clamp(0., 1.), rank))
        / (2e-4 * ARRIVAL);
    retire_pose(position, velocity, elapsed)
}

pub fn opacity(flight: f32) -> f32 {
    1. - smoothstep(1.25, 1.5, 1.5 * flight)
}

pub fn wind(sheet_uv: [f32; 2], jitter: [f32; 2]) -> [f32; 2] {
    let p = [sheet_uv[0] - 0.5, sheet_uv[1] - 0.5];
    let gust = (p[1] * 3. + p[0] * 1.7).sin();
    let bend = (50. + 14. * gust + 12. * (jitter[0] - 0.5))
        .clamp(30., 70.)
        .to_radians();
    let heading = (12. * (p[0] * 2.2 + p[1] * 1.4).sin() + 96. * (jitter[1] - 0.5)).to_radians();
    let slope = bend.tan();
    [-heading.cos() * slope, heading.sin() * slope]
}

pub fn drift(sheet_uv: [f32; 2], jitter: [f32; 2], wind: [f32; 2]) -> [f32; 2] {
    let right = 0.02 + 0.06 * (jitter[0] - 0.5) + 0.01 * ((sheet_uv[1] - 0.5) * 3.).sin();
    [right, 0.045 * wind[1] / wind[0].hypot(wind[1])]
}

pub fn wind_distance(flight: f32) -> f32 {
    let u = flight / 0.85;
    1.5 * 0.85 / 5. * u.powi(5)
}

/// Departure travel in camera units per unit depth. `side` 1 blows left.
pub fn travel(
    flight: f32,
    offset: [f32; 2],
    wind: [f32; 2],
    drift: [f32; 2],
    side: f32,
) -> [f32; 3] {
    let depth = 1.5 * flight;
    let along = wind_distance(flight);
    let lateral = [
        (drift[0] * flight + wind[0] * along) * side,
        drift[1] * flight + wind[1] * along,
    ];
    [
        -offset[0] * depth + lateral[0],
        -offset[1] * depth + lateral[1],
        depth,
    ]
}

pub fn spin(flight: f32, seeds: [f32; 3]) -> f32 {
    let angle = (0.5 + seeds[0]) * std::f32::consts::TAU;
    angle
        * (flight / (0.85 + (1. - 0.85) * seeds[1])).clamp(0., 1.)
        * if seeds[2] < 0.5 { -1. } else { 1. }
}

#[test]
fn interrupted_backings_brighten_briefly_then_recede() {
    use crate::transition_fade::graph_alpha;
    for (time, alpha) in [(0., 0.5), (0.05, 0.576817), (0.15, 0.406166), (0.25, 0.096872), (0.4, 0.)] {
        assert!((graph_alpha(retire_progress(0.15, time)) - alpha).abs() < 1e-5);
    }
    // A graph still invisible at the switch can briefly enter the fade range.
    assert!(graph_alpha(retire_progress(0.31, 0.05)) > 0.);
    assert_eq!(retire_progress(0.15, DEPARTURE), 1.);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mobile_limits_dust_before_sharing_it_across_views_and_panes() {
        assert_eq!(dust_per_pane(32768, 1, true), 2048);
        assert_eq!(dust_per_pane(32768, 4, true), 512);
        assert_eq!(dust_per_pane(32768, 4, false), 4096);
        assert_eq!(dust_per_pane(16000, 2, false), 4000);
        assert_eq!(dust_per_pane(16000, 2, true), 1024);
        assert_eq!(dust_per_pane(512, 2, true), 128);
        assert_eq!(dust_per_pane(0, 0, true), 1);
    }

    fn close(a: f32, b: f32) {
        assert!((a - b).abs() < 1e-4, "{a} != {b}");
    }

    #[test]
    fn cohorts_release_like_scatter_release() {
        assert_eq!(release(0.), 0.);
        assert_eq!(release(0.19), 0.);
        close(release(0.2), 1. / 6.);
        close(release(0.79), 1. / 6.);
        close(release(0.8), 1. / 3.);
    }

    #[test]
    fn departure_clock_matches_scatter_departure() {
        close(departure(0.), 0.);
        // u = 1 at 0.15 s: distance 0.075, flight (0.03 + 0.06) / 1.04.
        close(departure(0.15), 0.09 / 1.04);
        // Clamped at 1.1 s, the flight lands exactly on 1.
        close(departure(1.1), 1.);
        close(departure(5.), 1.);
        // A last-cohort piece has not left 300 ms in.
        close(clock(0.3 / DEPARTURE, 0.9), 0.);
        close(clock(1., 0.9), departure(1.5 - 1. / 3.));
    }

    #[test]
    fn arrivals_land_on_scatter_motion_clocks() {
        // Far away until the group's flight begins, at rest once it lands.
        close(arrival(1., 0.), 1.);
        close(arrival(0., 0.9), 0.);
        // The first group lands ARRIVAL_FLIGHT in; the last 333 ms later.
        close(arrival(1. - ARRIVAL_FLIGHT / ARRIVAL, 0.), 0.);
        assert!(arrival(1. - ARRIVAL_FLIGHT / ARRIVAL, 0.9) > 0.);
        // Retiring starts where the arrival was and flies back out.
        let at = arrival(0.5, 0.5);
        close(retire_flight(0.5, 0.5, 0.), at);
        assert!(retire_flight(0.5, 0.5, 1.) > at + 0.5);
    }

    /// 100 ranks, spaced as release_ranks assigns them.
    fn ranks() -> impl Iterator<Item = f32> {
        (0..100).map(|i| (i as f32 + 0.5) / 100.)
    }

    #[test]
    fn cohort_spread_runs_across_each_cohort() {
        close(cohort_spread(0.), -0.5);
        close(cohort_spread(0.1), 0.);
        close(cohort_spread(0.2), -0.5);
        close(cohort_spread(0.5), 0.);
        close(cohort_spread(0.8), -0.5);
        close(cohort_spread(0.9), 0.);
        close(cohort_spread(1.), 0.5);
    }

    #[test]
    fn spread_keeps_release_and_landing_instants() {
        for rank in ranks() {
            let start = release(rank);
            // Still before release, moving right after it, home at 1.1 s.
            assert_eq!(clock((start - 0.001).max(0.) / DEPARTURE, rank), 0., "rank {rank}");
            assert!(clock((start + 0.005) / DEPARTURE, rank) > 0., "rank {rank}");
            close(clock((start + 1.1) / DEPARTURE, rank), 1.);
            // The first 17 ms move as before the spread.
            let lift = clock((start + 1. / 60.) / DEPARTURE, rank);
            assert!((lift - departure(1. / 60.)).abs() < 1e-4, "rank {rank}: {lift}");
            // Arrivals leave far away and land on their cohort's instant.
            let leave = 1. - start / ARRIVAL;
            close(arrival(leave, rank), 1.);
            assert!(arrival(leave - 0.005, rank) < 1., "rank {rank}");
            let land = 1. - (ARRIVAL_FLIGHT + start) / ARRIVAL;
            close(arrival(land, rank), 0.);
            assert!(arrival(land + 0.005, rank) > 0., "rank {rank}");
        }
    }

    #[test]
    fn every_piece_keeps_a_smooth_forward_flight() {
        let step = 1. / 600.;
        for rank in ranks() {
            let mut previous = (clock(0., rank), arrival(1., rank));
            for i in 1..=600 {
                let t = i as f32 * step;
                let now = (clock(t, rank), arrival(1. - t, rank));
                // Never back, never a jump: under 1.25x the cruise speed.
                let speeds = [(now.0 - previous.0) / (step * DEPARTURE), (previous.1 - now.1) / (step * ARRIVAL)];
                for speed in speeds {
                    assert!(speed >= -1e-4, "rank {rank} at {t}: {speed}");
                    assert!(speed < 1.25 / 1.04, "rank {rank} at {t}: {speed}");
                }
                previous = now;
            }
        }
    }

    #[test]
    fn depth_spreads_inside_cohorts_and_closes_the_gaps_between_them() {
        // Depth toward the eye is 1.5 · flight (`travel`).
        let largest_step = |depths: &mut Vec<f32>| {
            depths.sort_by(f32::total_cmp);
            depths.windows(2).map(|w| w[1] - w[0]).fold(0., f32::max)
        };
        // Once all three cohorts fly (the last leaves at 333 ms).
        for seconds in [0.6_f32, 0.75, 0.9] {
            let progress = seconds / DEPARTURE;
            let mut spread: Vec<f32> = ranks().map(|rank| 1.5 * clock(progress, rank)).collect();
            // Without the spread every cohort is one sheet at one depth.
            let mut sheets: Vec<f32> = ranks().map(|rank| 1.5 * departure(seconds - release(rank))).collect();
            let before = largest_step(&mut sheets);
            let after = largest_step(&mut spread);
            assert!(before > 0.2, "{seconds} s: {before}");
            assert!(after < 0.5 * before, "{seconds} s: {after} vs {before}");
            // Each cohort now covers a range of depths, the middle one widest.
            let width = |from: f32, to: f32| {
                let depths: Vec<f32> = ranks().filter(|r| (from..to).contains(r)).map(|rank| 1.5 * clock(progress, rank)).collect();
                depths.iter().fold(f32::MIN, |a, &b| a.max(b)) - depths.iter().fold(f32::MAX, |a, &b| a.min(b))
            };
            assert!(width(0.2, 0.8) > 0.15, "{seconds} s: {}", width(0.2, 0.8));
        }
    }

    #[test]
    fn interrupted_spread_arrivals_retire_from_where_they_are() {
        for rank in ranks() {
            for phase in [0.2, 0.5, 0.8] {
                close(retire_flight(phase, rank, 0.), arrival(phase, rank));
            }
        }
    }

    #[test]
    fn opacity_clears_past_the_eye() {
        close(opacity(0.), 1.);
        close(opacity(1.25 / 1.5), 1.);
        close(opacity(1.), 0.);
    }

    #[test]
    fn wind_bends_left_between_30_and_70_degrees() {
        for x in 0..=4 {
            for y in 0..=4 {
                let uv = [x as f32 / 4., y as f32 / 4.];
                for jitter in [[0., 0.], [1., 1.], [0.5, 0.2]] {
                    let w = wind(uv, jitter);
                    assert!(w[0] < 0.);
                    let slope = w[0].hypot(w[1]);
                    assert!(slope >= 30_f32.to_radians().tan() - 1e-4);
                    assert!(slope <= 70_f32.to_radians().tan() + 1e-4);
                }
            }
        }
        // Centre, centred jitter: no gust, heading 0, bend 50°.
        let w = wind([0.5, 0.5], [0.5, 0.5]);
        close(w[0], -50_f32.to_radians().tan());
        close(w[1], 0.);
    }

    #[test]
    fn drift_and_travel_match_scatter_travel() {
        let w = [-1., 0.5];
        let d = drift([0.5, 0.5], [0.5, 0.5], w);
        close(d[0], 0.02);
        close(d[1], 0.045 * 0.5 / (1.25_f32).sqrt());
        close(wind_distance(0.85), 1.5 * 0.85 / 5.);
        let t = travel(0.5, [0.2, -0.1], w, d, 1.);
        let along = wind_distance(0.5);
        close(t[0], -0.2 * 0.75 + d[0] * 0.5 + w[0] * along);
        close(t[1], 0.1 * 0.75 + d[1] * 0.5 + w[1] * along);
        close(t[2], 0.75);
        // An earlier session mirrors only the arc.
        let mirrored = travel(0.5, [0.2, -0.1], w, d, -1.);
        close(mirrored[0], -0.2 * 0.75 - (d[0] * 0.5 + w[0] * along));
        close(mirrored[1], t[1]);
    }

    #[test]
    fn spin_turns_one_half_to_one_and_a_half_times() {
        close(spin(1., [0., 0., 1.]), std::f32::consts::PI);
        close(spin(1., [1., 1., 0.]), -3. * std::f32::consts::PI);
        close(spin(0.425, [0., 0., 1.]), std::f32::consts::PI * 0.5);
    }

    /// Mirrors `scatter_depth_smoke.gd` Part A: settling curve, departure
    /// acceleration/C1 cruise join, 20/60/20 release & arrival cohorts,
    /// mid-flight arrival depth spread, and FPS invariance.
    #[test]
    fn settling_curve_departure_acceleration_cohorts_and_fps_invariance_match_scatter_depth_smoke() {
        // Settling curve (scatter_flight): rank 0.1 has release 0 and cohort_spread 0.
        let settling: Vec<f32> = (0..=120)
            .map(|i| {
                let p = i as f32 / 120.;
                let phase = 1. - (1. - p) * ARRIVAL_FLIGHT / ARRIVAL;
                arrival(phase, 0.1)
            })
            .collect();
        assert!(settling[80] > 0.55 && settling[80] < 0.7, "steady mid pace: {}", settling[80]);
        assert!(settling[30] > 0.1 && settling[30] < 0.2, "last 300ms settling: {}", settling[30]);
        assert_eq!(settling[0], 0.);
        assert!(settling[1] < 2e-5, "final 10ms travel: {}", settling[1]);
        assert!((settling[120] - 1.).abs() < 1e-5);
        for w in settling.windows(2) {
            assert!(w[0] <= w[1], "monotonic settling: {} > {}", w[0], w[1]);
        }

        // Departure acceleration: smooth 0..150 ms ramp joining cruise C1-continuously.
        let dep: Vec<f32> = (0..=1100).map(|i| departure(i as f32 * 0.001)).collect();
        assert_eq!(dep[0], 0.);
        assert!(dep[1] < 0.0003);
        assert!((dep[1100] - 1.).abs() < 1e-5);
        for i in 1..150 {
            assert!(
                dep[i + 1] - dep[i] >= dep[i] - dep[i - 1] - 1e-6,
                "accelerating at {i} ms",
            );
        }
        let cruise = dep[701] - dep[700];
        assert!(((dep[150] - dep[149]) - cruise).abs() < 1e-6);
        assert!(((dep[151] - dep[150]) - cruise).abs() < 1e-6);
        assert!(dep[50] > 0.01 && dep[100] > 0.04 && dep[200] > 0.12);

        // Discrete 20/60/20 release schedule, gentle 17 ms lift, 167 ms flight, no inter-stage wave.
        let mut counts = [0usize; 3];
        for rank in ranks() {
            let r = release(rank);
            if r == 0. {
                counts[0] += 1;
                let lift = clock((1. / 60.) / DEPARTURE, rank);
                assert!(lift > 0.002 && lift < 0.006, "17ms lift {lift}");
                let mid = clock((10. / 60.) / DEPARTURE, rank);
                assert!(mid > 0.07 && mid < 0.14, "167ms in-flight {mid}");
            }
            if r < 0.167 {
                counts[1] += 1;
            }
            if r < 0.334 {
                counts[2] += 1;
            }
            assert!(
                r == 0. || (r - 1. / 6.).abs() < 1e-6 || (r - 1. / 3.).abs() < 1e-6,
                "discrete release {r}",
            );
        }
        assert_eq!(counts, [20, 80, 100]);

        let mut dep_moving = [0usize; 5];
        let dep_times = [0.05_f32, 0.16, 0.17, 0.33, 0.34];
        for rank in ranks() {
            for (step, &t) in dep_times.iter().enumerate() {
                if clock(t / DEPARTURE, rank) > 0. {
                    dep_moving[step] += 1;
                }
            }
        }
        assert_eq!(dep_moving, [20, 20, 80, 80, 100]);

        // Arrival 20/60/20 groups start & land in order; middle group spreads in depth mid-flight.
        let arr_times = [0.05_f32, 0.16, 0.17, 0.33, 0.34, 1.25, 1.36, 1.37, 1.53, 1.54];
        let mut arr_moving = [0usize; 5];
        let mut arr_landed = [0usize; 5];
        for (idx, rank) in ranks().enumerate() {
            let rep_idx = if idx < 20 { 0 } else if idx < 80 { 20 } else { 80 };
            let rep_rank = (rep_idx as f32 + 0.5) / 100.;
            for (step, &t) in arr_times.iter().enumerate() {
                let phase = 1. - t / ARRIVAL;
                let value = arrival(phase, rank);
                let first = arrival(phase, rep_rank);
                assert_eq!(value < 0.999_999, first < 0.999_999);
                assert_eq!(value < 1e-9, first < 1e-9);
                if step < 5 {
                    arr_moving[step] += usize::from(value < 0.999_999);
                } else {
                    arr_landed[step - 5] += usize::from(value < 1e-9);
                }
            }
        }
        assert_eq!(arr_moving, [20, 20, 80, 80, 100]);
        assert_eq!(arr_landed, arr_moving);
        let (mut nearest, mut farthest) = (1.0_f32, 0.0_f32);
        for idx in 20..80 {
            let v = arrival(0.5, (idx as f32 + 0.5) / 100.);
            nearest = nearest.min(v);
            farthest = farthest.max(v);
        }
        assert!(farthest - nearest > 0.05, "middle arrival depth spread: {}", farthest - nearest);

        // Frame-rate invariance across 12/30/60/120/144 FPS over 167 ms.
        let rates = [12.0_f32, 30., 60., 120., 144.];
        let mut max_err = 0.0_f32;
        for rank in ranks() {
            let samples: Vec<f32> = rates
                .iter()
                .map(|&fps| {
                    let mut elapsed = 0.0_f32;
                    for _ in 0..(fps / 6.0) as u32 {
                        elapsed += 1.0 / fps;
                    }
                    clock(elapsed / DEPARTURE, rank)
                })
                .collect();
            for &s in &samples[1..] {
                max_err = max_err.max((samples[0] - s).abs());
            }
        }
        assert!(max_err < 1e-6, "FPS timing error {max_err}");
    }

    /// Mirrors `scatter_depth_smoke.gd` camera approach, wind gust coherence,
    /// mirrored arrival, opacity cutoff, and velocity-preserving retirement.
    #[test]
    fn camera_approach_mirrored_arrival_and_retirement_velocity_match_scatter_depth_smoke() {
        let angle_deg_3 = |a: [f32; 3], b: [f32; 3]| {
            let dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
            let la = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
            let lb = (b[0] * b[0] + b[1] * b[1] + b[2] * b[2]).sqrt();
            (dot / (la * lb).max(1e-12)).clamp(-1., 1.).acos().to_degrees()
        };
        let angle_deg_2 = |a: [f32; 2], b: [f32; 2]| {
            let dot = a[0] * b[0] + a[1] * b[1];
            let la = a[0].hypot(a[1]);
            let lb = b[0].hypot(b[1]);
            (dot / (la * lb).max(1e-12)).clamp(-1., 1.).acos().to_degrees()
        };

        let mut right_down_then_left = 0usize;
        let mut max_turn = 0.0_f32;
        let mut min_bend = 90.0_f32;
        let mut max_bend = 0.0_f32;
        let mut min_heading = 90.0_f32;
        let mut max_heading = -90.0_f32;

        for grid in 0..25usize {
            let uv = [(grid % 5) as f32 * 0.25, (grid / 5) as f32 * 0.25];
            let offset = [(uv[0] - 0.5) * 2., (uv[1] - 0.5) * 2.];
            let jitter = [
                (grid as f32 * 0.618_034_f32).rem_euclid(1.),
                (grid as f32 * 0.414_213_57_f32).rem_euclid(1.),
            ];
            let w = wind(uv, jitter);
            let d = drift(uv, jitter, w);
            let heading = w[1].atan2(-w[0]).to_degrees();
            min_heading = min_heading.min(heading);
            max_heading = max_heading.max(heading);

            let mut prev_side = [0.0_f32; 2];
            let mut prev_z = 0.0_f32;
            let mut prev_tangent = [0.0_f32; 3];
            let mut started_right_down = false;

            for frame in 0..=120usize {
                let flight = frame as f32 / 120.;
                let leaving = travel(flight, offset, w, d, 1.);
                let incoming = travel(flight, offset, w, d, -1.);
                assert!((incoming[0] + leaving[0] + offset[0] * incoming[2] * 2.).abs() < 1e-5);
                assert!((incoming[1] - leaving[1]).abs() < 1e-6);
                assert_eq!(incoming[2], leaving[2]);
                if (72..=79).contains(&frame) {
                    assert!(
                        incoming[0] + offset[0] * incoming[2] > 0.,
                        "grid {grid} frame {frame}: incoming approaches from right",
                    );
                }

                let side = [leaving[0] + offset[0] * leaving[2], leaving[1] + offset[1] * leaving[2]];
                if frame == 0 {
                    assert_eq!(leaving, [0., 0., 0.]);
                    assert_eq!(incoming, [0., 0., 0.]);
                }
                if frame == 1 {
                    assert!(side[0].hypot(side[1]) / leaving[2] < 0.05);
                    started_right_down = side[0] > 4e-5 && side[1] > 4e-5;
                }
                if frame == 54 {
                    assert!(1. / (1. - leaving[2]) > 3.0);
                    assert!(side[0].hypot(side[1]) / (1. - leaving[2]) < 0.12);
                }
                if frame > 0 {
                    assert!(leaving[2] > prev_z);
                    let tangent = [(side[0] - prev_side[0]) * 120., (side[1] - prev_side[1]) * 120., 1.5];
                    if (2..=79).contains(&frame) {
                        max_turn = max_turn.max(angle_deg_3(prev_tangent, tangent));
                        assert!(tangent[0] <= prev_tangent[0] + 3e-5);
                    }
                    if frame >= 60 {
                        assert!(tangent[0] < 0.);
                    }
                    if frame == 60 && started_right_down && tangent[0] < 0. && tangent[1] > 0. {
                        right_down_then_left += 1;
                    }
                    assert!((side[1] - prev_side[1]) * w[1] >= -1e-6);
                    prev_tangent = tangent;
                }
                if frame == 103 {
                    let slope = (side[0] - prev_side[0]).hypot(side[1] - prev_side[1]) / (leaving[2] - prev_z);
                    let bend = slope.atan().to_degrees();
                    min_bend = min_bend.min(bend);
                    max_bend = max_bend.max(bend);
                }
                prev_side = side;
                prev_z = leaving[2];
            }
        }
        assert!(right_down_then_left >= 3, "right-down then left paths: {right_down_then_left}");
        assert!(max_turn < 2.0, "max turn {max_turn} deg");
        assert!(min_heading < -30. && max_heading > 30. && min_heading >= -60.01 && max_heading <= 60.01);
        assert!(min_bend >= 29.99 && max_bend <= 70.01 && max_bend - min_bend > 20.);

        // Neighbouring UV gust coherence (+0.005).
        for grid in 0..25usize {
            let uv = [(grid % 5) as f32 * 0.25, (grid / 5) as f32 * 0.25];
            let a = wind(uv, [0.25, 0.75]);
            let b = wind([uv[0] + 0.005, uv[1] + 0.005], [0.25, 0.75]);
            assert!((a[0].hypot(a[1]).atan() - b[0].hypot(b[1]).atan()).to_degrees().abs() < 0.4);
            assert!(angle_deg_2(a, b) < 0.25);
        }

        // Opacity stays > 0.99999 through 100/120 (eye + 25%) and clears at 120/120.
        for i in 0..=100 {
            assert!(opacity(i as f32 / 120.) > 0.99999);
        }
        assert_eq!(opacity(1.), 0.);

        // Retirement across 110 (phase, rank) × 151 steps: position & velocity continuity, bounds, finish.
        let mut max_vel_err = 0.0_f32;
        for run in 0..110usize {
            let phase = ((run % 11) as f32 + 0.5) / 12.;
            let rank = ((run / 11) as f32 + 0.5) / 10.;
            let start = arrival(phase, rank);
            let mut prev = retire_flight(phase, rank, 0.);
            assert!((prev - start).abs() < 1e-5);
            for i in 1..=150 {
                let value = retire_flight(phase, rank, i as f32 * 0.01);
                assert!(value >= -1e-5, "crossed pane: {value}");
                assert!((value - prev).abs() / 0.01 < 1.1, "speed exceeded 1.1");
                prev = value;
            }
            assert!(prev > 1., "retirement must finish by 1.5s: {prev}");
            let before = (arrival(phase - 1e-4, rank) - arrival(phase + 1e-4, rank)) / (2e-4 * ARRIVAL);
            let after = (retire_flight(phase, rank, 5e-5) - retire_flight(phase, rank, 0.)) / 5e-5;
            max_vel_err = max_vel_err.max((before - after).abs());
        }
        assert!(max_vel_err < 0.01, "velocity jump on retirement: {max_vel_err}");

        // Peak arrival speed matches peak departure speed within 10%.
        let (mut peak_arr, mut peak_dep) = (0.0_f32, 0.0_f32);
        for k in 0..1010usize {
            let phase = ((k % 101) as f32 + 0.5) / 102.;
            let rank = ((k / 101) as f32 + 0.5) / 10.;
            let arr_v = (arrival(phase - 1e-4, rank) - arrival(phase + 1e-4, rank)).abs() / (2e-4 * ARRIVAL);
            let dep_v = (clock(phase + 1e-4, rank) - clock(phase - 1e-4, rank)).abs() / (2e-4 * DEPARTURE);
            peak_arr = peak_arr.max(arr_v);
            peak_dep = peak_dep.max(dep_v);
        }
        assert!(peak_dep > 0. && (peak_arr / peak_dep - 1.).abs() < 0.1, "{peak_arr} vs {peak_dep}");
    }
}

/// Divide a captured rectangle in logical pixels. The original ink may span
/// many cells. Only the snapshot is cut, so this never reshapes text.
pub fn flight_tiles([x, y, w, h]: [f32; 4], mut emit: impl FnMut([f32; 4])) {
    // Bound allocation even for a huge offscreen pane at extreme zoom.
    let count = |length: f32| (length / 24.).ceil().clamp(1., 128.) as usize;
    let (cols, rows) = (count(w), count(h));
    for r in 0..rows {
        let top = h * r as f32 / rows as f32;
        let bottom = h * (r + 1) as f32 / rows as f32;
        for c in 0..cols {
            let left = w * c as f32 / cols as f32;
            let right = w * (c + 1) as f32 / cols as f32;
            emit([x + left, y + top, right - left, bottom - top]);
        }
    }
}

#[test]
fn flight_tiles_cover_a_joined_snapshot_without_gaps() {
    let mut area = 0.;
    let mut tiles = 0;
    flight_tiles([-0.5, 1.25, 1200., 801.], |[x, y, w, h]| {
        assert!(x >= -0.5 && y >= 1.25 && w <= 24. && h <= 24.);
        area += f64::from(w) * f64::from(h);
        tiles += 1;
    });
    assert_eq!(tiles, 50 * 34);
    assert!((area - 1200. * 801.).abs() < 0.01);
}
