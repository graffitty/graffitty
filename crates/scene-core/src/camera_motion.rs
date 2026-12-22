//! Camera flight state shared with Godot's `scenes/CameraMotion.gd`.
//!
//! The caller supplies displayed and destination frames, including saved framing
//! and interactive effects. This component does not cap delta or choose routes.
use crate::Pose;
use glam::{Quat, Vec3, Vec4};
use std::ops::{Add, Mul};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub transform: Pose,
    /// Tangent-space frustum: left, bottom, width, height at unit depth.
    pub rect: [f32; 4],
}

#[derive(Clone, Debug)]
pub struct CameraMotion {
    frame: Frame,
    velocity: Vec3,
    angular_velocity: Vec3,
    framing_velocity: Vec4,
    moving: bool,
    // GDScript clocks are double precision; accumulating display deltas in f32
    // can leave a 96-frame/60 Hz flight one frame short of its endpoint.
    // Lens retargets restart interpolation without resetting the spatial clock.
    path_offset: f64,
    elapsed: f64,
    duration: f64,
    start: Frame,
    target: Frame,
    points: Vec<Vec3>,
    times: Vec<f32>,
    // Elapsed time, spline time and spline rate. Keep elapsed time in f64
    // so adjacent knots on millimetre-long tails remain distinct.
    curve_times: Vec<(f64, f32, f32)>,
    tangents: Vec<Vec3>,
    angular_start: Vec3,
    framing_start: Vec4,
    route_start_rate: f32,
    /// retarget_on_path: re-time the existing spatial curve (route time from,
    /// to and initial rate), with an optional braking segment before a turn.
    clock: Option<PathClock>,
}

#[derive(Clone, Copy, Debug)]
struct PathClock {
    from: f64,
    to: f64,
    velocity: f64,
    brake: f64,
    turn: f64,
}

impl CameraMotion {
    pub fn new(frame: Frame) -> Self {
        Self {
            frame,
            start: frame,
            target: frame,
            velocity: Vec3::ZERO,
            angular_velocity: Vec3::ZERO,
            framing_velocity: Vec4::ZERO,
            moving: false,
            path_offset: 0.,
            elapsed: 0.,
            duration: 1.,
            points: Vec::new(),
            times: Vec::new(),
            curve_times: Vec::new(),
            tangents: Vec::new(),
            angular_start: Vec3::ZERO,
            framing_start: Vec4::ZERO,
            route_start_rate: 0.,
            clock: None,
        }
    }

    pub fn frame(&self) -> Frame {
        self.frame
    }
    pub fn route_points(&self) -> &[Vec3] {
        &self.points
    }
    pub fn stop(&mut self) {
        self.moving = false;
    }
    pub fn target(&self) -> Frame {
        self.target
    }
    pub fn velocity(&self) -> Vec3 {
        self.velocity
    }
    pub fn angular_velocity(&self) -> Vec3 {
        self.angular_velocity
    }
    pub fn framing_velocity(&self) -> Vec4 {
        self.framing_velocity
    }
    pub fn moving(&self) -> bool {
        self.moving
    }
    pub fn elapsed(&self) -> f32 {
        self.elapsed as f32
    }
    pub fn duration(&self) -> f32 {
        self.duration as f32
    }
    pub fn elapsed_seconds(&self) -> f64 {
        self.elapsed
    }
    pub fn duration_seconds(&self) -> f64 {
        self.duration
    }

    pub fn reset(&mut self, frame: Frame) {
        self.frame = frame;
        self.start = frame;
        self.target = frame;
        self.velocity = Vec3::ZERO;
        self.angular_velocity = Vec3::ZERO;
        self.framing_velocity = Vec4::ZERO;
        self.moving = false;
        self.elapsed = 0.;
        self.path_offset = 0.;
        self.clock = None;
    }

    /// Observe the frame actually displayed between flights. Its measured
    /// translation, local angular velocity and lens velocity seed the next one.
    pub fn observe(&mut self, frame: Frame, dt: f32) {
        if dt > 0. {
            self.velocity = (frame.transform.translation - self.frame.transform.translation) / dt;
            self.angular_velocity =
                rotation_vector(self.frame.transform.rotation.inverse() * frame.transform.rotation)
                    / dt;
            self.framing_velocity = (lens(frame.rect) - lens(self.frame.rect)) / dt;
        }
        self.frame = frame;
    }

    pub fn retarget(&mut self, destination: Frame, seconds: f32, route: &[Vec3]) {
        self.retarget_seconds(destination, f64::from(seconds), route);
    }

    pub fn retarget_seconds(&mut self, destination: Frame, seconds: f64, route: &[Vec3]) {
        self.start_route(destination, seconds.max(0.001), route);
    }

    fn start_route(&mut self, destination: Frame, seconds: f64, route: &[Vec3]) {
        self.path_offset = 0.;
        self.clock = None;
        self.start = self.frame;
        self.target = destination;
        self.duration = seconds;
        self.elapsed = 0.;
        self.angular_start = self.angular_velocity;
        self.framing_start = self.framing_velocity;
        self.points.clear();
        self.points.push(self.frame.transform.translation);
        for &point in route {
            if point.distance(*self.points.last().unwrap()) > 0.001
                && point.distance(destination.transform.translation) > 0.001
            {
                self.points.push(point);
            }
        }
        self.points.push(destination.transform.translation);
        let total: f32 = self
            .points
            .windows(2)
            .map(|pair| pair[1].distance(pair[0]).max(0.001))
            .sum();
        self.times.clear();
        self.times.push(0.);
        for pair in self.points.windows(2) {
            self.times.push(
                (f64::from(*self.times.last().unwrap())
                    + self.duration * f64::from(pair[1].distance(pair[0]).max(0.001))
                        / f64::from(total)) as f32,
            );
        }
        *self.times.last_mut().unwrap() = self.duration as f32;
        self.tangents.resize(self.points.len(), Vec3::ZERO);
        // Ease the clock over the whole route. A moving interruption begins at
        // unit clock rate so the full incoming velocity vector survives.
        self.route_start_rate = if self.velocity.length_squared() > 0.000001 {
            1.
        } else {
            0.
        };
        self.tangents[0] = if self.route_start_rate > 0. {
            self.velocity
        } else {
            (self.points[1] - self.points[0]) / self.times[1].max(0.001)
        };
        let last = self.points.len() - 1;
        self.tangents[last] = (self.points[last] - self.points[last - 1])
            / (self.duration - f64::from(self.times[last - 1])).max(0.001) as f32;
        if self.points.len() == 2 {
            self.tangents[0] = self.velocity;
            self.tangents[last] = Vec3::ZERO;
        }
        for i in 1..last {
            self.tangents[i] = (self.points[i + 1] - self.points[i - 1])
                / (self.times[i + 1] - self.times[i - 1]).max(0.001);
        }
        self.curve_times.clear();
        if last > 1 {
            self.schedule_bends();
        }
        self.moving = true;
    }

    /// Route time and its rate along the current spatial curve (Godot
    /// CameraMotion._path_clock), including a re-timed on-path clock.
    pub fn path_clock(&self, t: f64) -> (f64, f64) {
        let duration = self.path_offset + self.duration;
        let t = if self.path_offset == 0. {
            t
        } else {
            (self.path_offset + t * self.duration) / duration
        };
        if let Some(clock) = self.clock {
            if clock.brake > 0. {
                let seconds = t * duration;
                if seconds < clock.brake {
                    let u = seconds / clock.brake;
                    return (
                        quintic64(clock.from, clock.turn, clock.velocity * clock.brake, 0., u),
                        quintic_derivative64(
                            clock.from,
                            clock.turn,
                            clock.velocity * clock.brake,
                            0.,
                            u,
                        ) / clock.brake,
                    );
                }
                let span = duration - clock.brake;
                let u = (seconds - clock.brake) / span;
                return (
                    quintic64(clock.turn, clock.to, 0., 0., u),
                    quintic_derivative64(clock.turn, clock.to, 0., 0., u) / span,
                );
            }
            let span = clock.to - clock.from;
            if span == 0. {
                return (clock.to, 0.);
            }
            // The quintic stays monotone up to an entry slope of 2.5.
            // Absorb larger slopes analytically, even on sub-frame tails.
            let excess = clock.velocity * duration / span - 2.5;
            if excess > 0. {
                let q = quintic64(0., 1., 2.5, 0., t);
                let dq = quintic_derivative64(0., 1., 2.5, 0., t);
                let remaining = 1. / (1. + excess * t);
                return (
                    clock.to - span * (1. - q) * remaining,
                    span / duration * remaining * (dq + excess * remaining * (1. - q)),
                );
            }
            return (
                quintic64(clock.from, clock.to, clock.velocity * duration, 0., t),
                quintic_derivative64(clock.from, clock.to, clock.velocity * duration, 0., t)
                    / duration,
            );
        }
        if self.points.len() == 2 {
            return (t * duration, 1.);
        }
        let rate = f64::from(self.route_start_rate);
        if rate > 1. {
            // A bend just ahead can make the incoming clock rate enormous.
            // Ease small speed differences over up to 300 ms. Shorten that
            // window cubically as the incoming rate grows, so the extra
            // distance falls off even for a very short first segment.
            let excess = rate - 1.;
            let limit = (0.3 * excess / (duration * rate.powi(3))).min(1.);
            let x = excess * t / limit;
            let decay = 1. / (1. + x * x).sqrt();
            let remaining = 1. - limit * x * decay;
            let q = quintic64(0., 1., 1., 0., t);
            let dq = quintic_derivative64(0., 1., 1., 0., t);
            return (
                (1. - (1. - q) * remaining) * duration,
                dq * remaining + excess * decay.powi(3) * (1. - q),
            );
        }
        (
            quintic64(0., 1., rate, 0., t) * duration,
            quintic_derivative64(0., 1., rate, 0., t),
        )
    }

    /// Retarget an endpoint along the current spatial curve, as in Godot's
    /// `retarget_on_path`. Start at the incoming speed, brake, then retrace
    /// the path.
    pub fn retarget_on_path(&mut self, destination: Frame, seconds: f32) -> bool {
        self.retarget_on_path_seconds(destination, f64::from(seconds))
    }

    pub fn retarget_on_path_seconds(&mut self, destination: Frame, seconds: f64) -> bool {
        if !self.moving || self.points.len() < 2 {
            return false;
        }
        let eye = destination.transform.translation;
        let last = f64::from(*self.times.last().unwrap());
        let end = if eye.distance(self.points[0]) < 0.001 {
            0.
        } else if eye.distance(*self.points.last().unwrap()) < 0.001 {
            last
        } else {
            return false;
        };
        let (mut from, mut velocity) = self.path_clock(self.elapsed / self.duration);
        let (spline_now, spline_rate_now) = self.curve_sample(from, velocity);
        let spline_rate_now = f64::from(spline_rate_now);
        let new_duration = seconds.max(0.001);
        self.path_offset = 0.;
        if (end - from) * velocity < 0. && velocity.abs() > 0.000001 {
            // Re-schedule bends for the return leg's effective duration and
            // invert at the current spline position so velocity stays continuous.
            if self.points.len() > 2 {
                let mut schedule = std::mem::take(&mut self.curve_times);
                for _ in 0..2 {
                    let (at, slope) = invert_curve_times(&schedule, spline_now);
                    let rate = spline_rate_now / slope;
                    let room = if rate > 0. { last - at } else { at };
                    let brake = if rate.abs() > 0.000001 {
                        (new_duration * 0.15).min(room.max(0.) / rate.abs())
                    } else {
                        0.
                    };
                    let turn = at + rate * brake * 0.5;
                    let span = new_duration - brake;
                    let dist = (end - turn).abs();
                    let effective = if dist > 1e-6 {
                        span * last / dist
                    } else {
                        new_duration
                    };
                    schedule = self.on_path_bend_schedule(effective);
                }
                self.curve_times = schedule;
                let (at, slope) = invert_curve_times(&self.curve_times, spline_now);
                from = at;
                velocity = spline_rate_now / slope;
            } else if !self.curve_times.is_empty() {
                self.curve_times.clear();
                from = spline_now;
                velocity = spline_rate_now;
            }
            self.duration = new_duration;
            // A short braking segment stays inside the remaining forward
            // clearance; the return still gets the full requested duration.
            let room = if velocity > 0. { last - from } else { from };
            let brake = if velocity.abs() > 0.000001 {
                (self.duration * 0.15).min(room.max(0.) / velocity.abs())
            } else {
                0.
            };
            self.clock = Some(PathClock {
                from,
                to: end,
                velocity,
                brake,
                turn: from + velocity * brake * 0.5,
            });
        } else {
            self.clock = Some(PathClock {
                from,
                to: end,
                velocity,
                brake: 0.,
                turn: from,
            });
            self.duration = new_duration;
        }
        self.restart_lens(destination);
        true
    }

    fn restart_lens(&mut self, destination: Frame) {
        self.start = self.frame;
        self.target = destination;
        self.angular_start = self.angular_velocity;
        self.framing_start = self.framing_velocity;
        self.elapsed = 0.;
    }

    fn on_path_bend_schedule(&self, effective_duration: f64) -> Vec<(f64, f32, f32)> {
        let last = *self.times.last().unwrap();
        if self.points.len() <= 2 || last <= 0. || effective_duration <= 0. {
            return Vec::new();
        }
        let scale_ratio = (f64::from(last) / effective_duration) as f32;
        let tight = self.points.windows(3).enumerate().any(|(i, p)| {
            let a = p[1] - p[0];
            let b = p[2] - p[1];
            let angle = a.cross(b).length().atan2(a.dot(b));
            let span =
                (self.times[i + 1] - self.times[i]).min(self.times[i + 2] - self.times[i + 1]);
            angle.to_degrees() * 1.875 * scale_ratio > 250. * span
        });
        if !tight {
            return Vec::new();
        }
        let turn_weight =
            (0.5_f32 * (2.1_f32 / effective_duration as f32).max(1.).powf(2.3)).min(8.);
        self.bend_clock(last, turn_weight, 0.)
    }

    /// Retarget a changed destination lens without moving the arrival deadline
    /// or revisiting route waypoints already passed by the eased clock. A
    /// lens-only change keeps the route, its reversal and the deadline.
    pub fn retarget_remaining(&mut self, destination: Frame) {
        if !self.moving {
            return;
        }
        let seconds = self.duration - self.elapsed;
        let reversed = self.clock.is_some_and(|clock| clock.to == 0.);
        let last = self.points.len() - 1;
        let eye = destination.transform.translation;
        let endpoint = if reversed { 0 } else { last };
        if eye == self.points[endpoint] {
            let (from, rate) = self.path_clock(self.elapsed / self.duration);
            let end = self.clock.map_or(self.duration + self.path_offset, |c| c.to);
            // Follow Godot's quintic retiming when it stays monotone. During
            // braking or a fast approach, keep the original spatial timeline.
            if self.path_offset == 0.
                && seconds >= 0.001
                && (reversed || eye.distance(self.points[0]) >= 0.001)
                && (end - from) * rate >= 0.
                && rate.abs() * seconds <= 2.5 * (end - from).abs()
                && self.retarget_on_path_seconds(destination, seconds)
            {
                return;
            }
            self.path_offset += self.elapsed;
            self.duration = seconds;
            self.restart_lens(destination);
            return;
        }
        let route_time = self.path_clock(self.elapsed / self.duration).0;
        let (route_time, _) = self.curve_sample(route_time, 1.);
        // A small adjustment beyond the next waypoint affects only the
        // final Hermite segment. Rebuilding from here could turn a few
        // centimetres before the next bend into an entire approach leg.
        if last > 1 && !reversed
            && route_time < f64::from(self.times[last - 1])
            && eye.distance(self.points[last]) <= 0.01 * self.points[last].distance(self.points[last - 1])
        {
            self.points[last] = eye;
            self.path_offset += self.elapsed;
            self.duration = seconds;
            self.restart_lens(destination);
            return;
        }
        let remaining: Vec<_> = if reversed {
            (1..self.points.len() - 1)
                .rev()
                .filter(|&i| f64::from(self.times[i]) < route_time)
                .map(|i| self.points[i])
                .collect()
        } else {
            (1..self.points.len() - 1)
                .filter(|&i| f64::from(self.times[i]) > route_time)
                .map(|i| self.points[i])
                .collect()
        };
        // The existing deadline may be closer than a new flight's minimum duration.
        self.start_route(destination, seconds, &remaining);
    }

    // Map elapsed route time to the original Hermite spline. A short
    // diagonal can carry almost the entire turn between two long straights.
    fn schedule_bends(&mut self) {
        let duration = self.duration as f32;
        // Keep authored timing for gradual bends. The quintic clock peaks
        // at 1.875 times mean speed. A long approach must not mask a short turn.
        let tight = self.points.windows(3).enumerate().any(|(i, p)| {
            let a = p[1] - p[0];
            let b = p[2] - p[1];
            let angle = a.cross(b).length().atan2(a.dot(b));
            let span =
                (self.times[i + 1] - self.times[i]).min(self.times[i + 2] - self.times[i + 1]);
            angle.to_degrees() * 1.875 > 250. * span
        });
        if !tight {
            return;
        }
        if self.route_start_rate > 0. {
            // Plan the first bend at the same spatial scale as the rest of
            // the spline. Carry the measured speed in the clock instead.
            let nominal = (self.points[1] - self.points[0]).length() / self.times[1];
            self.route_start_rate = self.velocity.length() / nominal;
            self.tangents[0] = self.velocity.normalize() * nominal;
        }
        // Short flights need a larger fraction of their time for the same turn.
        let turn_weight = 0.5 + (2.1 / duration - 1.).clamp(0., 0.4) * 0.65;
        let clock = self.bend_clock(duration, turn_weight, self.route_start_rate);
        if let Some(first) = clock.first() {
            self.route_start_rate /= first.2;
        }
        self.curve_times = clock;
    }

    fn bend_clock(&self, duration: f32, turn_weight: f32, entry: f32) -> Vec<(f64, f32, f32)> {
        const STEPS: usize = 32;
        let mut clock = Vec::with_capacity((self.times.len() - 1) * STEPS + 1);
        clock.push((0., 0., 1_f32));
        for (i, pair) in self.times.windows(2).enumerate() {
            let span = pair[1] - pair[0];
            let mut prev = self.tangents[i];
            for j in 1..=STEPS {
                let u = j as f32 / STEPS as f32;
                let at = if j == STEPS {
                    pair[1]
                } else {
                    pair[0] + span * u
                };
                let step = (at - clock.last().unwrap().1) / duration;
                if step <= 0. {
                    continue;
                }
                let v = hermite_derivative(
                    self.points[i],
                    self.points[i + 1],
                    self.tangents[i] * span,
                    self.tangents[i + 1] * span,
                    u,
                );
                let angle = prev.cross(v).length().atan2(prev.dot(v));
                // The quintic clock already brakes near each endpoint. Fade
                // turn weighting over the outer 5% at each end so a centimetre-long
                // final bend cannot consume half the flight.
                let mid = at / duration - step * 0.5;
                let distance = if entry > 0. { 1. - mid } else { mid.min(1. - mid) };
                let edge = (distance / 0.05).clamp(0., 1.);
                let speed = step / (step + angle * turn_weight * edge * edge.sqrt());
                let last = clock.last_mut().unwrap();
                last.2 = last.2.min(speed * speed);
                clock.push((0., at, speed * speed));
                prev = v;
            }
        }
        // Limit acceleration on either side of a bend. Squared speed
        // varies linearly with distance at constant acceleration. A single
        // straight sample at an inflection must not restore cruising speed.
        // At normalized acceleration 2, cruising speed needs at least
        // one quarter of the route to fall to zero before normalization.
        const ACCELERATION: f32 = 2.;
        for i in 1..clock.len() {
            let delta = (clock[i].1 - clock[i - 1].1) / duration;
            clock[i].2 = clock[i].2.min(clock[i - 1].2 + 2. * ACCELERATION * delta);
        }
        for i in (0..clock.len() - 1).rev() {
            let delta = (clock[i + 1].1 - clock[i].1) / duration;
            clock[i].2 = clock[i].2.min(clock[i + 1].2 + 2. * ACCELERATION * delta);
        }
        for knot in &mut clock {
            knot.2 = knot.2.sqrt();
        }
        // Integrate constant acceleration between knots. Each knot has one
        // speed shared by both spans, even when their lengths differ greatly.
        for i in 1..clock.len() {
            let step = clock[i].1 - clock[i - 1].1;
            clock[i].0 = clock[i - 1].0 + f64::from(2. * step / (clock[i].2 + clock[i - 1].2));
        }
        if clock.len() < 2 || !clock.last().unwrap().0.is_finite() {
            return Vec::new();
        }
        let scale = f64::from(duration) / clock.last().unwrap().0;
        for knot in &mut clock {
            knot.0 *= scale;
            knot.2 /= scale as f32;
        }
        clock
    }

    fn curve_sample(&self, time: f64, rate: f64) -> (f64, f32) {
        sample_curve(&self.curve_times, time, rate)
    }

    pub fn advance(&mut self, dt: f32) -> Frame {
        self.advance_seconds(f64::from(dt))
    }

    pub fn advance_seconds(&mut self, dt: f64) -> Frame {
        if !self.moving || dt <= 0. {
            return self.frame;
        }
        self.elapsed = (self.elapsed + dt).min(self.duration);
        let t = (self.elapsed / self.duration) as f32;
        let (route_time, route_rate) = self.path_clock(self.elapsed / self.duration);
        let (route_time, route_rate) = self.curve_sample(route_time, route_rate);
        let mut segment = 0;
        while segment < self.points.len() - 2 && route_time > f64::from(self.times[segment + 1]) {
            segment += 1;
        }
        let span = (self.times[segment + 1] - self.times[segment]).max(0.00001);
        let u =
            ((route_time - f64::from(self.times[segment])) / f64::from(span)).clamp(0., 1.) as f32;
        let interpolate = if self.points.len() == 2 {
            quintic::<Vec3>
        } else {
            hermite::<Vec3>
        };
        let derivative = if self.points.len() == 2 {
            quintic_derivative::<Vec3>
        } else {
            hermite_derivative::<Vec3>
        };
        let eye = interpolate(
            self.points[segment],
            self.points[segment + 1],
            self.tangents[segment] * span,
            self.tangents[segment + 1] * span,
            u,
        );
        self.velocity = derivative(
            self.points[segment],
            self.points[segment + 1],
            self.tangents[segment] * span,
            self.tangents[segment + 1] * span,
            u,
        ) / span
            * route_rate;
        let from_q = self.start.transform.rotation;
        let delta = rotation_vector(from_q.inverse() * self.target.transform.rotation);
        let rotation = quintic(
            Vec3::ZERO,
            delta,
            self.angular_start * self.duration as f32,
            Vec3::ZERO,
            t,
        );
        let rotation_rate = quintic_derivative(
            Vec3::ZERO,
            delta,
            self.angular_start * self.duration as f32,
            Vec3::ZERO,
            t,
        ) / self.duration as f32;
        self.angular_velocity = rotation_velocity(rotation, rotation_rate);
        let lens_from = lens(self.start.rect);
        let lens_to = lens(self.target.rect);
        let value = quintic(
            lens_from,
            lens_to,
            self.framing_start * self.duration as f32,
            Vec4::ZERO,
            t,
        );
        self.framing_velocity = quintic_derivative(
            lens_from,
            lens_to,
            self.framing_start * self.duration as f32,
            Vec4::ZERO,
            t,
        ) / self.duration as f32;
        self.frame = Frame {
            transform: Pose::from_translation(eye)
                .with_rotation(from_q * rotation_quaternion(rotation)),
            rect: rect(value),
        };
        if self.elapsed >= self.duration {
            self.frame = self.target;
            self.moving = false;
            self.velocity = Vec3::ZERO;
            self.angular_velocity = Vec3::ZERO;
            self.framing_velocity = Vec4::ZERO;
        }
        self.frame
    }
}

fn sample_curve(clock: &[(f64, f32, f32)], time: f64, rate: f64) -> (f64, f32) {
    if clock.is_empty() {
        return (time, rate as f32);
    }
    let i = clock
        .partition_point(|p| p.0 < time)
        .saturating_sub(1)
        .min(clock.len() - 2);
    let (start, a, left) = clock[i];
    let (end, _, right) = clock[i + 1];
    let elapsed = (time - start).clamp(0., end - start);
    let speed = left + (right - left) * (elapsed / (end - start)) as f32;
    (
        f64::from(a) + elapsed * f64::from((left + speed) * 0.5),
        rate as f32 * speed,
    )
}

fn invert_curve_times(clock: &[(f64, f32, f32)], spline_time: f64) -> (f64, f64) {
    if clock.len() < 2 {
        return (spline_time, 1.);
    }
    let i = clock
        .partition_point(|p| f64::from(p.1) < spline_time)
        .saturating_sub(1)
        .min(clock.len() - 2);
    let (t0, s0, v0) = clock[i];
    let (t1, s1, v1) = clock[i + 1];
    let dt = t1 - t0;
    let s0 = f64::from(s0);
    let s1 = f64::from(s1);
    let v0 = f64::from(v0);
    let v1 = f64::from(v1);
    if dt <= 0. || v0 + v1 <= 0. {
        return (t0, v0.max(1e-6));
    }
    let ds = (spline_time - s0).clamp(0., (s1 - s0).max(0.));
    let accel = 0.5 * (v1 - v0) / dt;
    let elapsed = if accel.abs() < 1e-12 {
        if v0 > 0. { ds / v0 } else { 0. }
    } else {
        (-v0 + (v0 * v0 + 4. * accel * ds).max(0.).sqrt()) / (2. * accel)
    }
    .clamp(0., dt);
    let speed = v0 + (v1 - v0) * (elapsed / dt);
    (t0 + elapsed, speed.max(1e-6))
}

fn quintic64(a: f64, b: f64, va: f64, vb: f64, t: f64) -> f64 {
    let t3 = t * t * t;
    let blend = t3 * (10. + t * (-15. + 6. * t));
    a * (1. - blend)
        + b * blend
        + va * (t + t3 * (-6. + t * (8. - 3. * t)))
        + vb * (t3 * (-4. + t * (7. - 3. * t)))
}

fn quintic_derivative64(a: f64, b: f64, va: f64, vb: f64, t: f64) -> f64 {
    let rest = (1. - t) * (1. - t);
    (b - a) * 30. * t * t * rest
        + va * (rest * (1. + 2. * t - 15. * t * t))
        + vb * (t * t * (-12. + t * (28. - 15. * t)))
}

// Preserve endpoint velocity while landing with zero acceleration.
fn quintic<T>(a: T, b: T, va: T, vb: T, t: f32) -> T
where
    T: Copy + Mul<f32, Output = T> + Add<Output = T>,
{
    let t3 = t * t * t;
    let blend = t3 * (10. + t * (-15. + 6. * t));
    a * (1. - blend)
        + b * blend
        + va * (t + t3 * (-6. + t * (8. - 3. * t)))
        + vb * (t3 * (-4. + t * (7. - 3. * t)))
}

fn quintic_derivative<T>(a: T, b: T, va: T, vb: T, t: f32) -> T
where
    T: Copy + Mul<f32, Output = T> + Add<Output = T>,
{
    let rest = (1. - t) * (1. - t);
    let rate = 30. * t * t * rest;
    a * -rate
        + b * rate
        + va * (rest * (1. + 2. * t - 15. * t * t))
        + vb * (t * t * (-12. + t * (28. - 15. * t)))
}

fn hermite<T>(a: T, b: T, va: T, vb: T, t: f32) -> T
where
    T: Copy + Mul<f32, Output = T> + Add<Output = T>,
{
    a * (2. * t * t * t - 3. * t * t + 1.)
        + b * (-2. * t * t * t + 3. * t * t)
        + va * (t * t * t - 2. * t * t + t)
        + vb * (t * t * t - t * t)
}

fn hermite_derivative<T>(a: T, b: T, va: T, vb: T, t: f32) -> T
where
    T: Copy + Mul<f32, Output = T> + Add<Output = T>,
{
    a * (6. * t * t - 6. * t)
        + b * (-6. * t * t + 6. * t)
        + va * (3. * t * t - 4. * t + 1.)
        + vb * (3. * t * t - 2. * t)
}

fn rotation_vector(q: Quat) -> Vec3 {
    let mut q = q.normalize();
    if q.w < 0. {
        q = -q;
    }
    let xyz = Vec3::new(q.x, q.y, q.z);
    let length = xyz.length();
    if length > 0.000001 {
        xyz * (2. * length.atan2(q.w) / length)
    } else {
        Vec3::ZERO
    }
}

fn rotation_quaternion(value: Vec3) -> Quat {
    let angle = value.length();
    if angle > 0.000001 {
        Quat::from_axis_angle(value / angle, angle)
    } else {
        Quat::IDENTITY
    }
}

fn rotation_velocity(rotation: Vec3, rate: Vec3) -> Vec3 {
    let angle = rotation.length();
    let cross = rotation.cross(rate);
    if angle < 0.0001 {
        return rate - cross * 0.5;
    }
    rate - cross * ((1. - angle.cos()) / (angle * angle))
        + rotation.cross(cross) * ((angle - angle.sin()) / (angle * angle * angle))
}

fn lens(rect: [f32; 4]) -> Vec4 {
    Vec4::new(
        rect[0] + rect[2] * 0.5,
        rect[1] + rect[3] * 0.5,
        rect[2].max(0.000001).ln(),
        rect[3].max(0.000001).ln(),
    )
}

fn rect(lens: Vec4) -> [f32; 4] {
    let width = lens.z.exp();
    let height = lens.w.exp();
    [lens.x - width * 0.5, lens.y - height * 0.5, width, height]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(position: Vec3) -> Frame {
        Frame {
            transform: Pose::from_translation(position),
            rect: [-0.5, -0.3, 1., 0.6],
        }
    }
    fn close(a: f32, b: f32, tolerance: f32) {
        assert!(
            (a - b).abs() <= tolerance,
            "{a} != {b} (tolerance {tolerance})"
        );
    }

    #[test]
    fn small_target_moves_do_not_accumulate_into_a_landing_jump() {
        let mut motion = CameraMotion::new(at(Vec3::Z * 2.));
        motion.retarget(at(Vec3::Z), 2., &[]);
        for step in 1..=100 {
            motion.advance_seconds(0.01);
            motion.retarget_remaining(at(Vec3::Z * (1. - 0.0009 * step as f32)));
        }
        let before = motion.advance_seconds(0.9999);
        close(before.transform.translation.z, 0.91, 0.0001);
    }

    #[test]
    fn last_half_millisecond_resize_does_not_extend_a_direct_flight() {
        for shift in [0., 0.01] {
            let mut motion = CameraMotion::new(at(Vec3::ZERO));
            motion.retarget(at(Vec3::X), 2., &[]);
            motion.advance_seconds(1.9995);
            let mut end = at(Vec3::X * (1. + shift));
            end.rect[2] *= 1.1;
            motion.retarget_remaining(end);
            assert_eq!(motion.advance_seconds(0.0005), end);
            assert!(!motion.moving());
        }
    }

    #[test]
    fn resizing_a_loop_preserves_the_next_waypoint_and_submillisecond_deadline() {
        let mut end = at(Vec3::ZERO);
        let mut motion = CameraMotion::new(end);
        motion.retarget(end, 2., &[Vec3::X * 10., Vec3::new(10., 10., 0.)]);
        motion.advance_seconds(0.5);
        end.rect[2] *= 1.1;
        motion.retarget_remaining(end);
        assert!(motion.advance_seconds(0.6).transform.translation.y > 1.);
        motion.advance_seconds(0.8995);
        end.rect[2] *= 1.1;
        motion.retarget_remaining(end);
        assert_eq!(motion.advance_seconds(0.00051), end);
        assert!(!motion.moving());
    }

    #[test]
    fn repeated_resize_during_reversal_keeps_the_braking_deadline() {
        let mut motion = CameraMotion::new(at(Vec3::ZERO));
        let mut start = motion.frame();
        motion.retarget_seconds(at(Vec3::X * 30.), 2.1, &[
            Vec3::new(10., 4., 0.), Vec3::new(20., 4., 0.),
        ]);
        motion.advance_seconds(0.8);
        assert!(motion.retarget_on_path_seconds(start, 2.1));
        let mut reference = motion.clone();
        for _ in 0..24 {
            start.rect[2] += 0.001;
            motion.retarget_remaining(start);
            let current = motion.advance_seconds(1. / 60.);
            let expected = reference.advance_seconds(1. / 60.);
            assert!(current.transform.translation.distance(expected.transform.translation) < 0.0001);
        }
        assert!(motion.velocity().x < 0.);
    }

    #[test]
    fn stretching_the_final_return_millisecond_never_moves_backwards() {
        let start = at(Vec3::ZERO);
        let mut motion = CameraMotion::new(start);
        motion.retarget_seconds(at(Vec3::X * 30.), 2.1, &[]);
        motion.advance_seconds(1.05);
        assert!(motion.retarget_on_path_seconds(start, 0.2));
        motion.advance_seconds(0.1985);
        let before = motion.path_clock(motion.elapsed / motion.duration).0;
        assert!(motion.retarget_on_path_seconds(start, 2.1));
        let mut prior = before;
        for step in 0..=100 {
            let (time, speed) = motion.path_clock(step as f64 / 100.);
            assert!(time <= prior + 1e-12 && time >= 0. && speed <= 0.);
            prior = time;
        }
        assert_eq!(prior, 0.);
    }

    #[test]
    fn reverse_in_resize_frame_returns_along_the_entire_path() {
        let start = at(Vec3::ZERO);
        let mut motion = CameraMotion::new(start);
        let mut end = at(Vec3::X * 100.);
        motion.retarget(end, 2., &[Vec3::X * 50.]);
        let before = motion.advance_seconds(1.8);
        end.rect[2] *= 1.1;
        motion.retarget_remaining(end);
        assert!(motion.retarget_on_path_seconds(start, 0.4));
        let mut x = before.transform.translation.x;
        for _ in 0..40 {
            let next = motion.advance_seconds(0.01).transform.translation.x;
            assert!((x - next).abs() < 6., "jump from {x} to {next}");
            x = next;
        }
        close(x, 0., 0.001);
    }

    #[test]
    fn short_bend_between_long_straights_keeps_a_smooth_heading() {
        let route: Vec<_> = (0..=18)
            .map(|n| {
                let angle = (n as f32 * 5.).to_radians();
                Vec3::new(50. + 12. * angle.sin(), 12. * (1. - angle.cos()), 0.)
            })
            .collect();
        check_heading(&route, Vec3::new(62., 82., 0.));
    }

    #[test]
    fn a_single_short_diagonal_between_long_straights_limits_turn_speed() {
        let corner = Vec3::new(50., 0., 0.);
        let exit = corner + Vec3::new(2.828, 2.828, 0.);
        check_heading(&[corner, exit], exit + Vec3::Y * 70.);
    }

    #[test]
    fn bends_near_either_end_limit_turn_speed() {
        for straight in [4., 10., 110., 116.] {
            let corner = Vec3::X * straight;
            let exit = corner + Vec3::new(2.828, 2.828, 0.);
            check_heading(&[corner, exit], exit + Vec3::Y * (120. - straight));
        }
        let arc: Vec<_> = (0..=18)
            .map(|i| {
                let angle = (i as f32 * 5.).to_radians();
                Vec3::new(2. + 2. * angle.sin(), 2. * (1. - angle.cos()), 0.)
            })
            .collect();
        check_heading(&arc, Vec3::new(4., 56.86, 0.));
    }

    #[test]
    fn millimetre_tail_keeps_the_bend_schedule() {
        let corner = Vec3::X * 50.;
        let exit = corner + Vec3::new(2.828, 2.828, 0.);
        let end = exit + Vec3::Y * 70.;
        let mut motion = CameraMotion::new(at(Vec3::ZERO));
        motion.retarget_seconds(at(end), 2.1, &[corner, exit, end - Vec3::Y * 0.0011]);
        assert!(!motion.curve_times.is_empty());
        assert!(motion.curve_times.windows(2).all(|w| w[0].0 < w[1].0));
        assert_eq!(motion.advance_seconds(2.1), at(end));
    }

    fn check_heading(route: &[Vec3], destination: Vec3) {
        let end = at(destination);
        for (hz, tenths) in [(60, 21), (120, 21), (1000, 21), (60, 15), (120, 15), (1000, 15)] {
            let mut acc = 0_f32;
            let mut motion = CameraMotion::new(at(Vec3::ZERO));
            motion.retarget_seconds(end, tenths as f64 / 10., route);
            let mut previous = Vec3::ZERO;
            let mut peak = 0_f32;
            for _ in 0..(tenths * hz / 10) {
                motion.advance_seconds(1. / hz as f64);
                let v = motion.velocity();
                if previous.length() > 1. && v.length() > 1. {
                    peak = peak.max(previous.angle_between(v).to_degrees() * hz as f32);
                }
                acc = acc.max((v - previous).length() * hz as f32);
                previous = v;
            }
            assert!(acc < if tenths == 21 { 1200. } else { 2600. }, "peak acceleration {acc} at {hz} Hz");
            assert!(peak > 0. && peak <= 250., "{hz} Hz peak {peak}");
            assert_eq!(motion.advance(0.00001), end);
        }
    }

    #[test]
    fn moving_retarget_preserves_entry_speed_and_slows_at_the_turn() {
        for straight in [4., 50., 116.] {
            let corner = Vec3::X * straight;
            let exit = corner + Vec3::new(2.828, 2.828, 0.);
            let end = at(exit + Vec3::Y * (120. - straight));
            let mut motion = CameraMotion::new(at(Vec3::ZERO));
            motion.velocity = Vec3::X * 25.;
            motion.retarget_seconds(end, 2.1, &[corner, exit]);
            motion.advance_seconds(1e-8);
            assert!(motion.velocity().distance(Vec3::X * 25.) < 0.01);
            let mut peak = 0_f32;
            for tick in 0..252 {
                let a = motion.velocity();
                motion.advance_seconds(1. / 120.);
                let b = motion.velocity();
                if tick == 0 {
                    assert!(b.length() > 20., "abrupt brake on entry at {straight}");
                }
                if a.length().min(b.length()) > 1. {
                    peak = peak.max(a.angle_between(b).to_degrees() * 120.);
                }
            }
            assert_eq!(motion.frame(), end);
            assert!(peak > 0. && peak <= 250., "moving approach {straight} peak {peak}");
        }
    }

    #[test]
    fn moving_a_destination_just_before_a_bend_does_not_skip_the_turn() {
        let corner = Vec3::X * 50.;
        let exit = corner + Vec3::new(2.828, 2.828, 0.);
        let end = exit + Vec3::Y * 70.;
        for hz in [60, 120] {
            let mut motion = CameraMotion::new(at(Vec3::ZERO));
            motion.retarget_seconds(at(end), 2.1, &[corner, exit]);
            let start = motion.advance_seconds(0.798).transform.translation;
            let incoming = motion.velocity();
            assert!(start.distance(corner) < 0.1 && incoming.length() > 1.);
            let mut target = at(end + Vec3::X * 0.01);
            target.rect[2] += 0.001;
            motion.retarget_remaining(target);
            motion.advance_seconds(1e-10);
            assert!(motion.velocity().distance(incoming) < 0.01);
            let dt = 1. / f64::from(hz);
            let next = motion.advance_seconds(dt - 1e-10);
            let ratio = start.distance(next.transform.translation) / (incoming.length() * dt as f32);
            assert!((0.5..=1.5).contains(&ratio), "entry displacement ratio {ratio}");
            assert_eq!(motion.advance_seconds(2.1 - 0.798 - dt + 1e-10), target);
        }
    }

    #[test]
    fn world_reset_retires_the_previous_destination_and_motion() {
        let mut motion = CameraMotion::new(at(Vec3::ZERO));
        motion.retarget(at(Vec3::X * 50.), 2., &[]);
        motion.advance(0.5);
        let destination = at(Vec3::new(-15., 2.4, -8.));
        motion.reset(destination);
        assert_eq!(motion.target(), destination);
        assert_eq!(motion.advance(1.), destination);
        assert_eq!(motion.velocity(), Vec3::ZERO);
        assert!(!motion.moving());
    }

    #[test]
    fn double_precision_deadline_lands_without_an_extra_frame() {
        let mut motion = CameraMotion::new(at(Vec3::ZERO));
        let target = at(Vec3::X * 16.);
        motion.retarget_seconds(target, 3.2, &[]);
        motion.advance_seconds(0.65);
        motion.retarget_remaining(target);
        for remaining in [0.8, 0.4, 0.25, 0.1, 0.025, 0.0] {
            motion
                .advance_seconds(motion.duration_seconds() - motion.elapsed_seconds() - remaining);
        }
        assert!(!motion.moving());
        assert_eq!(motion.frame(), target);
    }

    #[test]
    fn direct_flight_has_authored_duration_and_analytic_quarter_samples() {
        let mut motion = CameraMotion::new(at(Vec3::ZERO));
        let target = at(Vec3::new(16., 0., 0.));
        motion.retarget(target, 1.6, &[]);
        motion.advance(0.4);
        close(motion.frame().transform.translation.x, 1.65625, 0.00001);
        close(motion.velocity().x, 10.546875, 0.00001);
        motion.advance(0.8);
        close(motion.frame().transform.translation.x, 14.34375, 0.00001);
        close(motion.velocity().x, 10.546875, 0.00001);
        assert!(motion.moving());
        motion.advance(10.);
        assert_eq!(motion.frame(), target);
        assert_eq!(motion.elapsed(), 1.6);
        assert_eq!(motion.velocity(), Vec3::ZERO);
        assert_eq!(motion.angular_velocity(), Vec3::ZERO);
        assert_eq!(motion.framing_velocity(), Vec4::ZERO);
        assert!(!motion.moving());
    }

    #[test]
    fn direct_and_routed_landings_have_vanishing_acceleration() {
        for route in [
            vec![],
            vec![Vec3::new(20., 0., 0.), Vec3::new(40., 0., 0.95)],
        ] {
            let mut motion = CameraMotion::new(at(Vec3::ZERO));
            let mut target = at(Vec3::new(40., 0., 1.));
            target.transform.rotation = Quat::from_rotation_y(0.8);
            target.rect = [-0.25, -0.2, 0.5, 0.4];
            motion.retarget(target, 2.1, &route);
            motion.advance(1.6);
            assert!(motion.moving() && motion.velocity().length() > 0.01);
            let speed = motion.velocity().length();
            motion.advance(0.25);
            assert!(motion.velocity().length() < speed);
            motion.advance(2.1 - motion.elapsed() - 0.001);
            // Final velocity divided by time remaining tends to zero too:
            // unlike a cubic stop, landing has no acceleration discontinuity.
            assert!(motion.velocity().length() / 0.001 < 0.4);
            assert!(motion.angular_velocity().length() / 0.001 < 0.01);
            assert!(motion.framing_velocity().length() / 0.001 < 0.01);
            motion.advance(0.002);
            assert!(!motion.moving());
            assert_eq!(motion.frame(), target);
        }
    }

    #[test]
    fn sixty_hertz_flight_lands_on_the_ninety_sixth_frame() {
        let mut motion = CameraMotion::new(at(Vec3::ZERO));
        let target = at(Vec3::new(16., 0., 0.));
        motion.retarget(target, 1.6, &[]);
        for _ in 0..95 {
            motion.advance(1. / 60.);
        }
        assert!(motion.moving());
        motion.advance(1. / 60.);
        assert!(!motion.moving());
        assert_eq!(motion.frame(), target);
    }

    #[test]
    fn lens_extents_interpolate_geometrically_and_orientation_uses_shortest_arc() {
        let mut start = at(Vec3::ZERO);
        start.rect = [-0.5, -1., 1., 2.];
        let mut target = start;
        target.rect = [-3.5, -2., 9., 8.];
        target.transform.rotation = -Quat::from_rotation_y(120_f32.to_radians());
        let mut motion = CameraMotion::new(start);
        motion.retarget(target, 1.6, &[]);
        motion.advance(0.8);
        for (actual, expected) in motion.frame().rect.into_iter().zip([-1., -1., 3., 4.]) {
            close(actual, expected, 0.000001);
        }
        assert!(
            motion
                .frame()
                .transform
                .rotation
                .angle_between(Quat::from_rotation_y(60_f32.to_radians()))
                < 0.001
        );
        close(
            motion.angular_velocity().y,
            120_f32.to_radians() * 1.875 / 1.6,
            0.00001,
        );
    }

    // The route and thresholds are Godot's tests/unit/routed_camera_test.gd.
    #[test]
    fn tiny_final_leg_does_not_accelerate_at_the_inflection() {
        let mut motion = CameraMotion::new(at(Vec3::ZERO));
        motion.retarget_seconds(
            at(Vec3::new(40., 0., 1.)),
            2.1,
            &[Vec3::X * 20., Vec3::new(40., 0., 0.95)],
        );
        let mut last = Vec3::ZERO;
        let mut peak = 0_f32;
        let mut speed = 0_f32;
        for _ in 0..2100 {
            motion.advance_seconds(0.001);
            let v = motion.velocity();
            speed = speed.max(v.length());
            peak = peak.max((v - last).length() * 1000.);
            last = v;
        }
        assert!(peak < 500., "peak acceleration {peak}");
        assert!(speed < 45., "approach speed {speed}");
    }

    #[test]
    fn reversing_a_scheduled_bend_keeps_speed_without_stalling_in_the_tail() {
        let start = at(Vec3::ZERO);
        let mut motion = CameraMotion::new(start);
        motion.retarget_seconds(
            at(Vec3::new(40., 0., 1.)),
            2.1,
            &[Vec3::X * 20., Vec3::new(40., 0., 0.95)],
        );
        assert!(!motion.curve_times.is_empty());
        motion.advance_seconds(1.15);
        let prior = motion.velocity();
        assert!(motion.retarget_on_path_seconds(start, 2.1));
        motion.advance_seconds(0.00001);
        assert!(motion.velocity().distance(prior) < 0.02);
        motion.advance_seconds(0.95);
        assert!(motion.frame().transform.translation.x < 35.);
        assert_eq!(motion.advance_seconds(2.1), start);
    }

    #[test]
    fn short_final_route_leg_decelerates_before_landing() {
        let mut motion = CameraMotion::new(at(Vec3::ZERO));
        let target = at(Vec3::new(40., 0., 1.));
        motion.retarget(
            target,
            1.6,
            &[
                Vec3::new(20., 0., 0.),
                Vec3::new(40., 0., 0.),
                Vec3::new(40., 0., 0.95),
            ],
        );
        let mut peak = 0_f32;
        let mut late = 0_f32;
        for i in 0..160 {
            motion.advance(0.01);
            peak = peak.max(motion.velocity().length());
            if i >= 151 {
                late = late.max(motion.velocity().length());
            }
        }
        assert!(
            late < peak * 0.35,
            "short final leg retained cruising speed: {late}/{peak}"
        );
        assert!(
            motion
                .frame()
                .transform
                .translation
                .distance(target.transform.translation)
                < 0.0001
        );
        assert!(motion.velocity().length() < 0.0001);
    }

    #[test]
    fn routed_interruption_preserves_incoming_vector_velocity() {
        let mut motion = CameraMotion::new(at(Vec3::ZERO));
        motion.retarget(at(Vec3::new(30., 0., 0.)), 1.6, &[]);
        motion.advance(0.6);
        let before = motion.velocity();
        let position = motion.frame().transform.translation;
        motion.retarget(
            at(Vec3::new(10., 0., 20.)),
            1.6,
            &[position + Vec3::new(3., 0., 2.), Vec3::new(10., 0., 18.)],
        );
        motion.advance(0.00001);
        assert!(motion.velocity().distance(before) < 0.02);
        let measured = (motion.frame().transform.translation - position) / 0.00001;
        assert!(
            measured.distance(before) < 0.2,
            "displayed velocity {measured} != {before}"
        );
    }

    #[test]
    fn changing_rotation_axis_retains_angular_and_lens_derivatives() {
        let mut motion = CameraMotion::new(at(Vec3::ZERO));
        let mut target = at(Vec3::X * 5.);
        target.transform.rotation = Quat::from_rotation_y(1.2);
        target.rect = [-1., -0.6, 2., 1.2];
        motion.retarget(target, 1.6, &[]);
        motion.advance(0.6);
        let before = motion.frame();
        let angular = motion.angular_velocity();
        let framing = motion.framing_velocity();
        target.transform.rotation = Quat::from_rotation_x(-0.9);
        target.rect = [-0.2, -0.5, 0.4, 1.];
        motion.retarget(target, 1.6, &[]);
        assert_eq!(motion.frame(), before);
        motion.advance(0.0001);
        assert!(motion.angular_velocity().distance(angular) < 0.001);
        assert!(motion.framing_velocity().distance(framing) < 0.001);
        let measured = rotation_vector(
            before.transform.rotation.inverse() * motion.frame().transform.rotation,
        ) / 0.0001;
        assert!(measured.distance(angular) < 0.005);
    }

    #[test]
    fn resize_keeps_current_frame_derivatives_waypoints_and_arrival_deadline() {
        let mut motion = CameraMotion::new(at(Vec3::ZERO));
        let mut destination = at(Vec3::new(40., 0., 10.));
        motion.retarget(
            destination,
            1.6,
            &[Vec3::new(10., 0., 0.), Vec3::new(30., 0., 10.)],
        );
        motion.advance(0.7);
        let before = motion.frame();
        let velocity = motion.velocity();
        // A moved destination eye re-fits only the unvisited waypoints.
        destination.transform.translation = Vec3::new(40., 0., 11.);
        motion.retarget_remaining(destination);
        assert_eq!(motion.frame(), before);
        close(motion.duration(), 0.9, 0.00001);
        assert!(
            !motion.points.contains(&Vec3::new(10., 0., 0.)),
            "passed waypoint was revisited"
        );
        assert!(
            motion.points.contains(&Vec3::new(30., 0., 10.)),
            "unvisited waypoint was dropped"
        );
        motion.advance(0.00001);
        assert!(motion.velocity().distance(velocity) < 0.02);
        motion.advance(motion.duration());
        assert_eq!(motion.frame(), destination);
        assert!(!motion.moving());
    }

    #[test]
    fn lens_only_resize_keeps_the_route_clock_and_arrival_deadline() {
        // Godot retarget_remaining: same eye, new frustum -> retarget_on_path.
        let mut motion = CameraMotion::new(at(Vec3::ZERO));
        let mut destination = at(Vec3::new(40., 0., 10.));
        let route = [Vec3::new(10., 0., 0.), Vec3::new(30., 0., 10.)];
        motion.retarget(destination, 1.6, &route);
        motion.advance(0.7);
        let before = motion.frame();
        let velocity = motion.velocity();
        destination.rect = [-0.25, -0.5, 0.5, 1.];
        motion.retarget_remaining(destination);
        assert_eq!(motion.frame(), before);
        close(motion.duration(), 0.9, 0.00001);
        assert_eq!(
            motion.points.len(),
            route.len() + 2,
            "the spatial route is kept"
        );
        motion.advance(0.00001);
        assert!(motion.velocity().distance(velocity) < 0.05);
        motion.advance(motion.duration());
        assert_eq!(motion.frame(), destination);
        assert!(!motion.moving());
    }

    #[test]
    fn returning_to_the_departure_brakes_and_retraces_the_same_path() {
        let start = at(Vec3::ZERO);
        let route = [Vec3::new(10., 5., 0.), Vec3::new(30., 5., 10.)];
        let mut outbound = CameraMotion::new(start);
        outbound.retarget(at(Vec3::new(40., 0., 10.)), 2.1, &route);
        let mut highest = 0_f32;
        for _ in 0..300 {
            highest = highest.max(outbound.advance(1. / 120.).transform.translation.y);
        }
        let mut motion = CameraMotion::new(start);
        motion.retarget(at(Vec3::new(40., 0., 10.)), 2.1, &route);
        motion.advance(0.9);
        let velocity = motion.velocity();
        assert!(motion.retarget_on_path(start, 2.1));
        // The camera keeps its forward speed, brakes, then comes back along
        // the outbound curve and lands exactly at the departure.
        motion.advance(0.01);
        assert!(motion.velocity().dot(velocity) > 0., "no instant reversal");
        let mut furthest = 0_f32;
        for _ in 0..300 {
            let frame = motion.advance(1. / 120.);
            furthest = furthest.max(frame.transform.translation.y);
        }
        assert!(
            furthest <= highest + 0.001,
            "the return stays on the outbound curve ({furthest} > {highest})"
        );
        assert_eq!(motion.frame(), start);
        assert!(!motion.moving());
        // An eye that is not a route endpoint cannot be resumed on path.
        motion.retarget(at(Vec3::new(40., 0., 10.)), 2.1, &route);
        motion.advance(0.5);
        assert!(!motion.retarget_on_path(at(Vec3::new(5., 5., 5.)), 2.1));
    }

    #[test]
    fn observing_displayed_effects_seeds_next_flight_and_zero_delta_keeps_velocity() {
        let mut motion = CameraMotion::new(at(Vec3::ZERO));
        let mut displayed = at(Vec3::new(1., 2., 3.));
        displayed.transform.rotation = Quat::from_rotation_y(0.2);
        displayed.rect = [-1., -0.6, 2., 1.2];
        motion.observe(displayed, 0.1);
        assert_eq!(motion.velocity(), Vec3::new(10., 20., 30.));
        close(motion.angular_velocity().y, 2., 0.00001);
        close(motion.framing_velocity().z, 2_f32.ln() / 0.1, 0.00001);
        let velocity = motion.velocity();
        motion.observe(displayed, 0.);
        assert_eq!(motion.velocity(), velocity);
        motion.retarget(at(Vec3::new(10., 0., 0.)), 1.6, &[]);
        assert_eq!(motion.advance(0.), displayed);
        assert_eq!(motion.advance(-1.), displayed);
        motion.reset(displayed);
        assert!(!motion.moving());
        assert_eq!(motion.velocity(), Vec3::ZERO);
    }

    #[test]
    fn moving_interruption_resize_keeps_forward_motion_without_stopping() {
        let corner = Vec3::new(4., 0., 0.);
        let exit = corner + Vec3::new(2.828, 2.828, 0.);
        let end = at(exit + Vec3::Y * 116.);
        let mut resized = end;
        resized.rect = [-0.25, -0.5, 0.5, 1.];

        for (initial_speed, resize_at) in [(60., 0.001), (60., 0.05), (0., 1.7)] {
            let mut motion = CameraMotion::new(at(Vec3::ZERO));
            motion.velocity = Vec3::X * initial_speed;
            motion.retarget_seconds(end, 2.1, &[corner, exit]);
            motion.advance_seconds(resize_at);
            let before = motion.frame();
            let prior = motion.velocity();
            motion.retarget_remaining(resized);
            assert_eq!(motion.frame(), before);
            close(motion.duration(), (2.1 - resize_at) as f32, 0.0001);
            motion.advance_seconds(1e-6);
            assert!(
                motion.velocity().distance(prior) < 0.05,
                "resize at {resize_at} jumped velocity"
            );
            let mut min_speed = f32::INFINITY;
            let mut peak_turn = 0_f32;
            let mut previous = motion.velocity();
            let steps = (motion.duration_seconds() * 120.).ceil() as usize + 2;
            for _ in 0..steps {
                motion.advance_seconds(1. / 120.);
                let v = motion.velocity();
                if motion.moving() && motion.elapsed_seconds() < motion.duration_seconds() * 0.7 {
                    min_speed = min_speed.min(v.length());
                }
                if previous.length().min(v.length()) > 1. {
                    peak_turn = peak_turn.max(previous.angle_between(v).to_degrees() * 120.);
                }
                previous = v;
            }
            assert!(
                min_speed > 1.,
                "same-direction resize at {resize_at} stalled to {min_speed}"
            );
            assert!(
                peak_turn <= 250.,
                "same-direction resize at {resize_at} peak turn {peak_turn}"
            );
            assert_eq!(motion.frame(), resized);
            assert!(!motion.moving());
        }
    }

    #[test]
    fn short_reversal_reschedules_bends_to_limit_turn_speed() {
        let start = at(Vec3::ZERO);
        let corner = Vec3::X * 50.;
        let exit = corner + Vec3::new(2.828, 2.828, 0.);
        let diag_route = vec![corner, exit];
        let diag_end = at(exit + Vec3::Y * 70.);
        let arc_route: Vec<_> = (0..=18)
            .map(|n| {
                let angle = (n as f32 * 5.).to_radians();
                Vec3::new(50. + 12. * angle.sin(), 12. * (1. - angle.cos()), 0.)
            })
            .collect();
        let arc_end = at(Vec3::new(62., 82., 0.));

        for (route, end) in [(&diag_route[..], diag_end), (&arc_route[..], arc_end)] {
            for rev_duration in [2.1, 1.5, 1.0] {
                let mut motion = CameraMotion::new(start);
                motion.retarget_seconds(end, 2.1, route);
                motion.advance_seconds(1.5);
                let prior = motion.velocity();
                assert!(motion.retarget_on_path_seconds(start, rev_duration));
                motion.advance_seconds(1e-5);
                assert!(motion.velocity().distance(prior) < 0.02);
                let mut previous = motion.velocity();
                let mut peak_turn = 0_f32;
                let steps = (rev_duration * 120.).ceil() as usize + 2;
                for _ in 0..steps {
                    motion.advance_seconds(1. / 120.);
                    let v = motion.velocity();
                    if previous.length().min(v.length()) > 1. {
                        peak_turn = peak_turn.max(previous.angle_between(v).to_degrees() * 120.);
                    }
                    previous = v;
                }
                assert!(
                    peak_turn > 0. && peak_turn <= 250.,
                    "reversal duration {rev_duration} peak turn {peak_turn}"
                );
                assert_eq!(motion.frame(), start);
                assert!(!motion.moving());
            }
        }

        // A late same-direction resize on a gradual route can still reverse to start.
        let mut gradual = CameraMotion::new(start);
        let gradual_end = at(Vec3::X * 30.);
        gradual.retarget_seconds(
            gradual_end,
            2.1,
            &[Vec3::new(10., 4., 0.), Vec3::new(20., 4., 0.)],
        );
        gradual.advance_seconds(1.75);
        gradual.retarget_remaining(gradual_end);
        gradual.advance_seconds(0.05);
        let prior = gradual.velocity();
        assert!(gradual.retarget_on_path_seconds(start, 1.5));
        gradual.advance_seconds(1e-5);
        assert!(gradual.velocity().distance(prior) < 0.02);
        assert_eq!(gradual.advance_seconds(1.6), start);
        assert!(!gradual.moving());
    }

    #[test]
    fn reversal_retraces_the_sampled_3d_curve_and_keeps_displayed_velocity() {
        let start = at(Vec3::ZERO);
        let end = at(Vec3::new(30., 0., 0.));
        let route = [Vec3::new(8., 5., 3.), Vec3::new(22., 3., -2.)];
        let mut reference = CameraMotion::new(start);
        reference.retarget_seconds(end, 2.1, &route);
        let mut samples = Vec::with_capacity(2001);
        samples.push(Vec3::ZERO);
        for _ in 0..2000 {
            reference.advance_seconds(2.1 / 2000.0);
            samples.push(reference.frame().transform.translation);
        }

        let mut motion = CameraMotion::new(start);
        motion.retarget_seconds(end, 2.1, &route);
        motion.advance_seconds(0.8);
        let before = motion.frame();
        let speed = motion.velocity();
        assert!(motion.retarget_on_path_seconds(start, 2.1));
        assert_eq!(motion.frame(), before);
        motion.advance_seconds(0.00001);
        assert!(
            motion.velocity().distance(speed) < 0.02,
            "reversal jumped velocity: {} vs {}",
            motion.velocity(),
            speed
        );

        let mut peak = motion.path_clock(0.0).0;
        let mut turned = false;
        let step = motion.duration_seconds() / 500.0;
        for _ in 0..500 {
            motion.advance_seconds(step);
            let at = motion.path_clock(motion.elapsed_seconds() / motion.duration_seconds()).0;
            if at < peak {
                turned = true;
            }
            peak = peak.max(at);
            let origin = motion.frame().transform.translation;
            let nearest = samples
                .iter()
                .map(|point| point.distance(origin))
                .fold(f32::INFINITY, f32::min);
            assert!(
                nearest < 0.04,
                "reverse-flight frame left the original 3D curve: distance {nearest} at {origin}"
            );
        }
        assert!(turned);
        assert_eq!(motion.frame(), start);
        assert!(!motion.moving());
    }

    #[test]
    fn repeated_reversal_and_resize_keep_route_geometry_and_landing() {
        let start = at(Vec3::ZERO);
        let mut end = at(Vec3::new(30., 0., 0.));
        let route = [Vec3::new(10., 4., 0.), Vec3::new(20., 4., 0.)];
        let mut motion = CameraMotion::new(start);
        motion.retarget_seconds(end, 2.1, &route);
        motion.advance_seconds(0.9);
        let geometry = motion.route_points().to_vec();
        assert!(motion.retarget_on_path_seconds(start, 2.1));
        motion.advance_seconds(0.3);
        assert!(motion.retarget_on_path_seconds(end, 2.1));
        motion.advance_seconds(0.2);
        let remaining = motion.duration_seconds() - motion.elapsed_seconds();
        end.rect = [-0.2, -0.4, 0.4, 0.8];
        motion.retarget_remaining(end);
        assert_eq!(motion.route_points(), geometry.as_slice());
        assert!((motion.duration_seconds() - remaining).abs() < 1e-6);
        motion.advance_seconds(motion.duration_seconds());
        assert_eq!(motion.frame(), end);
        assert!(!motion.moving());
    }

    #[test]
    fn reversal_brakes_inside_route_bounds_near_endpoints() {
        let start = at(Vec3::ZERO);
        let end = at(Vec3::new(30., 0., 0.));
        let routed = [Vec3::new(10., 5., 0.), Vec3::new(20., 5., 0.)];
        for fraction in [0.001_f64, 0.1, 0.5, 0.9, 0.999] {
            for route in [&[][..], &routed[..]] {
                let mut motion = CameraMotion::new(start);
                motion.retarget_seconds(end, 2.1, route);
                motion.advance_seconds(2.1 * fraction);
                assert!(motion.retarget_on_path_seconds(start, 2.1));
                assert!(
                    (motion.duration_seconds() - 2.1).abs() < 1e-6,
                    "fraction {fraction} rushed return duration: {}",
                    motion.duration_seconds()
                );
                for i in 0..=1000 {
                    let (at, _) = motion.path_clock(i as f64 / 1000.0);
                    assert!(
                        (-0.0001..=2.1001).contains(&at),
                        "fraction {fraction} sample {i} escaped path bounds: {at}"
                    );
                }
            }
        }
    }
}
