//! Finger flings for chrome lists and menus: a port of Graffitty's
//! `crates/scene-core/src/fling.rs` (`ScrollMotion`), which terminals and the
//! Graffitty frontend use. This fork stays app-agnostic, so it keeps its own
//! copy; change both together.
//!
//! - Release velocity: Chromium's quadratic least-squares fit over the last
//!   100 ms; moves 40 ms apart mean the finger stopped, a lift 80 ms after
//!   the last move does not fling.
//! - Fling start: 50 to 8000 px/s per axis (Android's `ViewConfiguration`).
//! - Glide: UIScrollView's normal deceleration, velocity × 0.998 per ms.
//! - Repeated flicks: Chromium's fling booster.
//!
//! Positions are logical pixels; times are milliseconds on one clock.

use gpui::{Point, point};
use std::collections::VecDeque;

type Vec2 = Point<f32>;

const ZERO: Vec2 = point(0., 0.);

fn length(v: Vec2) -> f32 {
    (v.x * v.x + v.y * v.y).sqrt()
}

fn dot(a: Vec2, b: Vec2) -> f32 {
    a.x * b.x + a.y * b.y
}

pub(crate) const MIN_FLING_VELOCITY: f32 = 50.;
pub(crate) const MAX_FLING_VELOCITY: f32 = 8000.;

// --- Velocity tracker (LSQ2, no weighting) ---------------------------------

const HISTORY: usize = 20;
const HORIZON_MS: i64 = 100;
/// Moves this far apart mean the finger stopped in between.
const MOVE_STOPPED_MS: i64 = 40;
/// A lift this long after the last move means the finger stopped first.
const UP_STOPPED_MS: i64 = 80;
/// A lone move across a slow frame must show deliberate flick speed.
const MIN_SPARSE_FLING_SPEED: f32 = 150.;

/// Least-squares polynomial fit by Gram-Schmidt QR, as Chromium's
/// `SolveLeastSquares`.
fn solve_least_squares(x: &[f32], y: &[f32], n: usize) -> Option<[f32; 3]> {
    let m = x.len();
    let mut a = [[0f32; HISTORY]; 3];
    for h in 0..m {
        a[0][h] = 1.;
        for i in 1..n {
            a[i][h] = a[i - 1][h] * x[h];
        }
    }
    let mut q = [[0f32; HISTORY]; 3];
    let mut r = [[0f32; 3]; 3];
    for j in 0..n {
        q[j][..m].copy_from_slice(&a[j][..m]);
        for i in 0..j {
            let dot: f32 = (0..m).map(|h| q[i][h] * q[j][h]).sum();
            for h in 0..m {
                q[j][h] -= dot * q[i][h];
            }
        }
        let norm = (0..m).map(|h| q[j][h] * q[j][h]).sum::<f32>().sqrt();
        if norm < 0.000001 {
            return None;
        }
        for h in 0..m {
            q[j][h] /= norm;
        }
        for i in 0..n {
            r[j][i] = if i < j { 0. } else { (0..m).map(|h| q[j][h] * a[i][h]).sum() };
        }
    }
    let mut b = [0f32; 3];
    for i in (0..n).rev() {
        b[i] = (0..m).map(|h| q[i][h] * y[h]).sum();
        for j in (i + 1..n).rev() {
            b[i] -= r[i][j] * b[j];
        }
        b[i] /= r[i][i];
    }
    Some(b)
}

#[derive(Default, Debug)]
struct VelocityTracker {
    /// (time, position), oldest first.
    samples: VecDeque<(i64, Vec2)>,
}

impl VelocityTracker {
    fn clear(&mut self) {
        self.samples.clear();
    }

    fn last_time(&self) -> Option<i64> {
        self.samples.back().map(|sample| sample.0)
    }

    fn add(&mut self, now: i64, position: Vec2) {
        // A report that does not move the finger is not a new touch event.
        if self.samples.back().is_some_and(|&(_, last)| last == position) {
            return;
        }
        // Moves reported together (several fingers) are one event.
        if self.samples.back().is_some_and(|&(time, _)| time == now) {
            self.samples.pop_back();
        }
        self.samples.push_back((now, position));
        while self.samples.len() > HISTORY {
            self.samples.pop_front();
        }
    }

    /// A lone slow-frame segment can launch a fast flick. A slower segment
    /// needs a recent move with similar speed and direction.
    fn sparse_velocity(&self, velocity: Vec2, previous_time: i64, previous_position: Vec2) -> Vec2 {
        if length(velocity) >= MIN_SPARSE_FLING_SPEED {
            return velocity;
        }
        if let Some(&(time, position)) = self.samples.iter().rev().nth(2) {
            let gap = previous_time - time;
            if (1..UP_STOPPED_MS).contains(&gap) {
                let preceding = (previous_position - position) * (1000. / gap as f32);
                if length(preceding - velocity) <= length(velocity) * 0.5 {
                    return velocity;
                }
            }
        }
        ZERO
    }

    /// Pixels per second at the newest sample: the slope of a quadratic fit
    /// over the last `HORIZON_MS`, evaluated there.
    fn velocity(&self, released: i64) -> Vec2 {
        let mut samples = self.samples.iter().rev().copied();
        let Some((newest, position)) = samples.next() else { return ZERO };
        let mut recent = vec![(newest, position)];
        let mut later = newest;
        for (time, earlier_position) in samples {
            let gap = later - time;
            if gap >= MOVE_STOPPED_MS {
                if recent.len() == 1 && gap < UP_STOPPED_MS {
                    let velocity = (position - earlier_position) * (1000. / gap as f32);
                    return self.sparse_velocity(velocity, time, earlier_position);
                }
                break;
            }
            if newest - time > HORIZON_MS {
                break;
            }
            recent.push((time, earlier_position));
            later = time;
        }
        let m = recent.len();
        if m < 2 {
            return ZERO;
        }
        let time: Vec<f32> = recent.iter().map(|(t, _)| -((newest - t) as f32) / 1000.).collect();
        let xs: Vec<f32> = recent.iter().map(|(_, p)| p.x).collect();
        let ys: Vec<f32> = recent.iter().map(|(_, p)| p.y).collect();
        // Android can extrapolate the last move beyond the actual lift.
        // A short correction within touch slop must not reverse a steady
        // flick. A linear fit includes the real endpoint without amplifying
        // the correction into the release velocity.
        let lift_adjustment = match recent.as_slice() {
            [(end, tip), (last, prior), (before, earlier), ..] => {
                let tail = *tip - *prior;
                let preceding = *prior - *earlier;
                let distance = length(tail);
                let slow_tail = distance * 1000. <= MIN_FLING_VELOCITY * (end - last) as f32;
                released - end <= 8 && released - last < MOVE_STOPPED_MS
                    && length(preceding) * 1000. >= MIN_SPARSE_FLING_SPEED * (last - before) as f32
                    && ((distance <= 1. && slow_tail) || (distance <= 4. && dot(tail, preceding) < 0.))
            }
            _ => false,
        };
        let n = if lift_adjustment { 2 } else { m.min(3) };
        match (solve_least_squares(&time, &xs, n), solve_least_squares(&time, &ys, n)) {
            (Some(bx), Some(by)) => point(bx[1], by[1]),
            _ => ZERO,
        }
    }
}

// --- Apple deceleration -----------------------------------------------------

/// `UIScrollView.DecelerationRate.normal`: velocity keeps this share per ms.
const DECELERATION_RATE: f32 = 0.998;
/// A glide this close to its end has ended, in pixels.
const END_THRESHOLD: f32 = 0.5;

/// Exponential decay constant, per second.
fn decay() -> f32 {
    -1000. * DECELERATION_RATE.ln()
}

/// How far a fling at `speed` px/s glides.
fn fling_distance(speed: f32) -> f32 {
    speed / decay()
}

#[derive(Clone, Copy, Debug)]
struct Glide {
    started: i64,
    /// The velocity it started with, after any boost.
    launch: Vec2,
    direction: Vec2,
    speed: f32,
    /// Distance already handed out by `advance`.
    travelled: f32,
}

impl Glide {
    fn new(velocity: Vec2, now: i64) -> Self {
        let speed = length(velocity);
        Self { started: now, launch: velocity, direction: velocity / speed, speed, travelled: 0. }
    }

    fn elapsed(&self, now: i64) -> f32 {
        ((now - self.started) as f32 / 1000.).max(0.)
    }

    fn velocity_at(&self, now: i64) -> Vec2 {
        self.direction * (self.speed * (-decay() * self.elapsed(now)).exp())
    }
}

// --- Fling booster ----------------------------------------------------------

/// Both the gliding fling and the new one must be this fast to add up.
const MIN_BOOST_FLING_SPEED: f32 = 350.;
/// The drag between them must keep at least this speed.
const MIN_BOOST_SCROLL_SPEED: f32 = 150.;
/// …with no pause longer than this.
const BOOST_TIMEOUT_MS: i64 = 50;
/// From landing on a glide to the drag's first movement.
const BOOST_LANDING_MS: i64 = 2 * BOOST_TIMEOUT_MS;

#[derive(Clone, Copy, Debug)]
struct Boost {
    launch: Vec2,
    current: Vec2,
    cutoff: i64,
    last_drag: Option<i64>,
}

// --- Scroll motion ----------------------------------------------------------

/// A finger drag and the glide after it.
#[derive(Default, Debug)]
pub(crate) struct ScrollMotion {
    tracker: VelocityTracker,
    /// Finger travel since it landed.
    position: Vec2,
    glide: Option<Glide>,
    velocity: Vec2,
    boost: Option<Boost>,
}

impl ScrollMotion {
    /// The glide's current velocity; zero once it rests.
    pub(crate) fn velocity(&self) -> Vec2 {
        self.velocity
    }

    /// A finger landed. A glide stops here; it may still boost the next flick.
    pub(crate) fn begin(&mut self, now: i64) {
        self.boost = self.glide.map(|glide| Boost {
            launch: glide.launch,
            current: glide.velocity_at(now),
            cutoff: now + BOOST_LANDING_MS,
            last_drag: None,
        });
        self.glide = None;
        self.velocity = ZERO;
        self.reset_samples(now);
    }

    /// Restart velocity tracking from here (fingers joined or lifted).
    pub(crate) fn reset_samples(&mut self, now: i64) {
        self.tracker.clear();
        self.position = ZERO;
        self.tracker.add(now, self.position);
    }

    /// Records finger travel since it landed, before the recognizer scrolls.
    pub(crate) fn sample(&mut self, travel: Vec2, now: i64) {
        self.tracker.add(now, travel);
    }

    pub(crate) fn track(&mut self, delta: Vec2, now: i64) {
        self.position += delta;
        self.tracker.add(now, self.position);
        if let Some(boost) = &mut self.boost {
            let pace = boost.last_drag.map(|last| (now - last) as f32 / 1000.).filter(|elapsed| *elapsed >= 0.001);
            let keeps = now <= boost.cutoff
                && dot(boost.launch, delta) > 0.
                && pace.is_none_or(|elapsed| length(delta / elapsed) >= MIN_BOOST_SCROLL_SPEED);
            if keeps {
                boost.last_drag = Some(now);
                boost.cutoff = now + BOOST_TIMEOUT_MS;
            } else {
                self.boost = None;
            }
        }
    }

    /// The finger lifted: a fast enough release glides on.
    pub(crate) fn release(&mut self, now: i64) {
        let boost = self.boost.take();
        self.glide = None;
        self.velocity = ZERO;
        let stopped = self.tracker.last_time().is_none_or(|last| now - last >= UP_STOPPED_MS);
        let mut velocity = if stopped { ZERO } else { self.tracker.velocity(now) };
        velocity = point(
            velocity.x.clamp(-MAX_FLING_VELOCITY, MAX_FLING_VELOCITY),
            velocity.y.clamp(-MAX_FLING_VELOCITY, MAX_FLING_VELOCITY),
        );
        if velocity.x.abs() <= MIN_FLING_VELOCITY && velocity.y.abs() <= MIN_FLING_VELOCITY {
            return;
        }
        if let Some(boost) = boost.filter(|boost| {
            now <= boost.cutoff
                && dot(boost.launch, velocity) > 0.
                && length(boost.current) >= MIN_BOOST_FLING_SPEED
                && length(velocity) >= MIN_BOOST_FLING_SPEED
        }) {
            velocity += boost.launch;
        }
        self.glide = Some(Glide::new(velocity, now));
        self.velocity = velocity;
    }

    /// Distance the glide moved since the last call.
    pub(crate) fn advance(&mut self, now: i64) -> Vec2 {
        let Some(glide) = &mut self.glide else { return ZERO };
        let distance = fling_distance(glide.speed);
        let fade = (-decay() * glide.elapsed(now)).exp();
        let mut covered = distance * (1. - fade);
        if distance - covered < END_THRESHOLD {
            covered = distance;
        }
        let delta = glide.direction * (covered - glide.travelled);
        glide.travelled = covered;
        if covered >= distance {
            self.glide = None;
            self.velocity = ZERO;
        } else {
            self.velocity = glide.direction * (glide.speed * fade);
        }
        delta
    }

    pub(crate) fn stop(&mut self) {
        self.glide = None;
        self.boost = None;
        self.velocity = ZERO;
        self.tracker.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A drag sampled every 8 ms at `velocity`, lifted 8 ms after its last move.
    fn flick(motion: &mut ScrollMotion, start: i64, velocity: Vec2) -> i64 {
        motion.begin(start);
        for step in 1..=10 {
            motion.track(velocity * 0.008, start + step * 8);
        }
        motion.release(start + 88);
        start + 88
    }

    #[test]
    fn a_steady_drag_glides_at_its_speed_and_rests() {
        let mut motion = ScrollMotion::default();
        let lifted = flick(&mut motion, 0, point(0., 2000.));
        assert!((motion.velocity().y - 2000.).abs() < 1., "{:?}", motion.velocity());
        let (mut now, mut travelled) = (lifted, 0.);
        while motion.velocity() != ZERO && now < lifted + 10_000 {
            now += 16;
            travelled += motion.advance(now).y;
        }
        assert!((travelled - fling_distance(2000.)).abs() < 0.5, "{travelled}");
    }

    #[test]
    fn rests_and_slow_releases_do_not_fling() {
        let mut motion = ScrollMotion::default();
        flick(&mut motion, 0, point(0., 40.));
        assert_eq!(motion.velocity(), ZERO, "slower than 50 px/s");
        motion.begin(1000);
        for step in 1..=10 {
            motion.track(point(0., 16.), 1000 + step * 8);
        }
        motion.release(1080 + UP_STOPPED_MS);
        assert_eq!(motion.velocity(), ZERO, "rested 80 ms before lifting");
        flick(&mut motion, 2000, point(30_000., 0.));
        assert_eq!(motion.velocity().x, MAX_FLING_VELOCITY);
    }

    #[test]
    fn a_quick_second_flick_adds_the_first_launch() {
        let mut motion = ScrollMotion::default();
        let lifted = flick(&mut motion, 0, point(0., 2000.));
        motion.advance(lifted + 100);
        flick(&mut motion, lifted + 100, point(0., 2000.));
        assert!((motion.velocity().y - 4000.).abs() < 2., "{:?}", motion.velocity());
    }
}
