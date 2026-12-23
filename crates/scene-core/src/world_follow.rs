//! The 3D world camera follows the pane camera.
//!
//! The panes move on screen by one similarity, [`Follow`]: deliberate zoom,
//! pan, Overview and a tab switch's glide. The world camera dollies and pans
//! so a wall at the view's focus distance moves the same way. Nearer scenery
//! then moves more and farther scenery less: real perspective and parallax.
//!
//! - [`follow_eye`]: the moved eye, for a world rendered each frame.
//! - [`image_rect`]: one 2D transform of the finished, overscanned image, for
//!   a world streamed once at a fixed pose. It has no parallax.
//! - [`SwitchDolly`]: a subtle dolly through a tab Push/Pull, so the world
//!   moves even when both tabs show the same view.
//! - [`FollowBlend`]: carries the world through a fit's animation.
//!
//! Pure math: plain inputs, no frontend or GPU types.
use glam::{Vec2, Vec3};

/// The screen map `p ↦ zoom · p + offset` (window pixels, y down) that takes
/// the panes from their rest to where they are shown.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Follow {
    pub zoom: f32,
    pub offset: Vec2,
}

impl Default for Follow {
    fn default() -> Self {
        Self::REST
    }
}

impl Follow {
    pub const REST: Self = Self { zoom: 1., offset: Vec2::ZERO };

    /// Between two workspace projections `(scale, x, y)`: a canvas point `c`
    /// shows at `(x, y) + scale · (c − area origin)`. `origin`: where those
    /// coordinates start in the window.
    pub fn between(rest: (f32, f32, f32), shown: (f32, f32, f32), origin: Vec2) -> Self {
        let zoom = shown.0 / rest.0.max(1e-6);
        let from = Vec2::new(rest.1, rest.2) + origin;
        let to = Vec2::new(shown.1, shown.2) + origin;
        Self { zoom, offset: to - from * zoom }
    }

    pub fn apply(self, point: Vec2) -> Vec2 {
        point * self.zoom + self.offset
    }

    /// This map, then a zoom by `factor` about `centre`.
    pub fn dolly(self, factor: f32, centre: Vec2) -> Self {
        Self { zoom: self.zoom * factor, offset: centre + (self.offset - centre) * factor }
    }

    /// From `self` to `to` at `t`: zoom in log space, offset linearly.
    pub fn blend(self, to: Self, t: f32) -> Self {
        let t = t.clamp(0., 1.);
        if t == 0. || self == to { return self; }
        if t == 1. { return to; }
        let zoom = (self.zoom.max(1e-6).ln() * (1. - t) + to.zoom.max(1e-6).ln() * t).exp();
        Self { zoom, offset: self.offset.lerp(to.offset, t) }
    }

    /// The camera's sideways move, in rest pixels at the wall (y down): the
    /// wall point the panes now show at `centre` comes to the frustum centre.
    /// Exact while the world zooms as the panes do.
    pub fn lateral(self, centre: Vec2) -> Vec2 {
        (centre - self.offset) / self.zoom.max(1e-6) - centre
    }

    /// How far the canvas centre moves on screen when the world zooms by
    /// `zoom` instead of the panes' own: the world keeps the pane map's fixed
    /// point, so a zoom about a corner stays about that corner. The panes'
    /// own shift when `zoom` is theirs, and for a pure pan.
    pub fn centre_shift(self, centre: Vec2, zoom: f32) -> Vec2 {
        let spread = 1. - self.zoom;
        if zoom == self.zoom || spread.abs() < 1e-6 {
            return self.apply(centre) - centre;
        }
        // Apply the capped zoom before multiplying by the centre to avoid overflow.
        centre * (zoom - 1.) + self.offset * ((1. - zoom) / spread)
    }

    /// The camera's sideways move (rest pixels at the wall, y down) for a
    /// world zooming by `zoom`: the wall point shown at `centre` under the
    /// world's map comes to the frustum centre. [`Self::lateral`] at the panes' zoom.
    pub fn lateral_at(self, centre: Vec2, zoom: f32) -> Vec2 {
        -self.centre_shift(centre, zoom) / zoom.max(1e-6)
    }
}

/// Project the terminal sheet independently of scenery collision limits.
/// The same route and orientation drive both passes. A wall at the authored
/// focus distance projects exactly through the workspace zoom and pan.
pub fn terminal_camera(
    mut frame: crate::camera_motion::Frame,
    distance: f32,
    area: [f32; 4],
    follow: Follow,
) -> (crate::camera_motion::Frame, f32) {
    let [x, y, width, height] = area;
    let centre = Vec2::new(x + width * 0.5, y + height * 0.5);
    let unit = frame.rect[2] * distance / width.max(1.);
    let pan = follow.lateral(centre) * unit;
    let depth = distance / follow.zoom.max(1e-6);
    frame.transform.translation += frame.transform.rotation * Vec3::new(pan.x, -pan.y, depth - distance);
    (frame, depth)
}

/// How far the world camera may move along its view, as fractions of the
/// wall distance. The approach to each limit is smooth.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reach {
    /// Farthest pullback behind the rest eye.
    pub back: f32,
    /// Farthest move toward the wall (below 1).
    pub forward: f32,
    /// Farthest move sideways.
    pub side: f32,
}

/// Match the full pinch range. Leave room for the Overview animation
/// beyond the pinch minimum, while keeping the forward collision limit.
const PULLBACK: f32 = 1. / crate::main_detent::MIN_ZOOM;
pub const REACH: Reach = Reach { back: 2. * PULLBACK - 1., forward: 0.4, side: 3. };

/// Exact up to this fraction of a limit; beyond it the approach is smooth.
const KNEE: f32 = 0.5;

/// `value` itself while within `KNEE · limit`, then a tanh approach to
/// `limit` with the same slope at the knee: continuous, smooth, bounded.
fn soft_limit(value: f32, limit: f32) -> f32 {
    let knee = KNEE * limit;
    let size = value.abs();
    if size <= knee {
        return value;
    }
    let room = limit - knee;
    value.signum() * (knee + room * ((size - knee) / room).tanh())
}

/// The wall's zoom the camera shows for the panes' `zoom`: exactly it for
/// ordinary navigation, smoothly bounded by `reach` for deep zooms.
pub fn bounded_zoom(zoom: f32, reach: Reach) -> f32 {
    let u = zoom.max(1e-6).ln();
    let limit = if u < 0. { (1. + reach.back).ln() } else { -(1. - reach.forward.min(0.95)).ln() };
    if limit <= 0. {
        return 1.;
    }
    if u < 0. && reach == REACH {
        if zoom >= crate::main_detent::MIN_ZOOM {
            return zoom;
        }
        // Smoothly approach twice the maximum pinch distance beyond it.
        let extra = 1. / zoom.max(1e-6) - PULLBACK;
        return (PULLBACK + PULLBACK * (extra / (PULLBACK + extra))).recip();
    }
    soft_limit(u, limit).exp()
}

/// Keep the authored far plane in place when the eye retreats.
pub fn follow_far(far: f32, distance: f32, zoom: f32) -> f32 {
    far + distance * (bounded_zoom(zoom, REACH).recip() - 1.).max(0.)
}

/// The eye of a camera looking along `forward` (`up` need not be
/// orthogonal) that shows a wall at `distance` moved by `follow`.
/// `tan_half_y`: the vertical half-field tangent; `height`: the canvas
/// height in the pixels `follow` uses; `centre`: the canvas centre there.
/// Pure translation: the view direction and field of view stay as they are.
pub fn follow_eye(
    eye: Vec3,
    forward: Vec3,
    up: Vec3,
    distance: f32,
    tan_half_y: f32,
    height: f32,
    centre: Vec2,
    follow: Follow,
    reach: Reach,
) -> Vec3 {
    let forward = forward.normalize_or(Vec3::NEG_Z);
    let right = forward.cross(up).normalize_or(Vec3::X);
    let up = right.cross(forward);
    let distance = distance.max(1e-3);
    let zoom = bounded_zoom(follow.zoom, reach);
    // World units per pixel at the wall. Pixels are square, so the
    // horizontal scale is the same on tall and wide canvases.
    let unit = 2. * tan_half_y.max(1e-4) * distance / height.max(1.);
    // Past the knee the dolly is bounded; the sideways move uses that same
    // zoom (about the panes' fixed point), then its own smooth bound.
    let side = follow.lateral_at(centre, zoom) * unit;
    // Measure lateral reach at the new depth so an off-centre pinch keeps its pivot.
    let side = limit_pan(side, reach.side * distance / zoom.min(1.));
    eye + forward * distance * (1. - 1. / zoom) + right * side.x - up * side.y
}

fn limit_pan(side: Vec2, limit: f32) -> Vec2 {
    // Length without overflow: huge pans square past f32 otherwise.
    let largest = side.abs().max_element();
    let length = if largest > 0. { (side / largest).length() * largest } else { 0. };
    if length > 0. { side * (soft_limit(length, limit) / length) } else { side }
}

/// Graffitty supplies the fully framed terminal eye in world units. Recover
/// its zoom and pan relative to the authored place before limiting scenery.
pub fn scenery_eye(rest: Vec3, forward: Vec3, terminal: Vec3, distance: f32) -> Vec3 {
    let distance = distance.max(1e-3);
    let forward = forward.normalize_or(Vec3::NEG_Z);
    let delta = terminal - rest;
    let along = delta.dot(forward);
    let zoom = distance / (distance - along).max(1e-6);
    let bounded = bounded_zoom(zoom, REACH);
    let travel = distance * (1. - 1. / bounded);
    let mut lateral = delta - forward * along;
    // Preserve the zoom pivot, including off-centre magnification.
    if along.abs() > 1e-6 * distance && (bounded - zoom).abs() > 1e-6 {
        lateral *= travel / along;
    }
    let length = lateral.length();
    if length > 0. {
        lateral *= soft_limit(length, REACH.side * distance / bounded.min(1.)) / length;
    }
    rest + forward * travel + lateral
}

/// A streamed world's field-of-view overscan: the image covers this much
/// more than the canvas, so a follow never shows its edge. Its texture keeps
/// the canvas's pixel budget, so at rest the scenery is that much softer.
pub const OVERSCAN: f32 = 1.3;

/// A streamed world's reach: the image never zooms out past its overscan.
pub const IMAGE_REACH: Reach = Reach { back: OVERSCAN - 1., forward: REACH.forward, side: REACH.side };

/// The streamed vertical half-field tangent for `tan_half_y` on screen.
pub fn overscan_tan(tan_half_y: f32) -> f32 {
    tan_half_y * OVERSCAN
}

/// Where the overscanned image of a fixed-pose world goes so its wall moves
/// by `follow`: `[x, y, w, h]` for `bounds` (same pixels).
///
/// It approximates [`follow_eye`] as if all scenery sat at the wall, with no
/// parallax. Near rest it moves exactly with the wall. It always covers
/// `bounds`: the zoom stays above `1 / OVERSCAN` and the pan is squeezed
/// smoothly within the edge left. At rest it is `bounds` grown by
/// `OVERSCAN` about its centre.
pub fn image_rect(bounds: [f32; 4], follow: Follow) -> [f32; 4] {
    let size = Vec2::new(bounds[2], bounds[3]);
    let centre = Vec2::new(bounds[0], bounds[1]) + size * 0.5;
    let zoom = bounded_zoom(follow.zoom, IMAGE_REACH);
    let shown = size * OVERSCAN * zoom;
    let margin = ((shown - size) * 0.5).max(Vec2::splat(1e-3));
    let shift = follow.centre_shift(centre, zoom);
    let middle = centre + Vec2::new(soft_limit(shift.x, margin.x), soft_limit(shift.y, margin.y));
    [middle.x - shown.x * 0.5, middle.y - shown.y * 0.5, shown.x, shown.y]
}

/// Push/Pull's peak dolly, in octaves of wall zoom. Subtle, and visible
/// when both tabs show the same view.
pub const DOLLY_OCTAVES: f32 = 0.15;
/// A dolly left without its switch eases back to rest over this long.
pub const DOLLY_RELEASE: f64 = 0.25;

fn smoothstep(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}

/// Zero at both ends with zero speed there, 1 at the middle.
fn bump(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    let b = 4. * t * (1. - t);
    b * b
}

/// The world's dolly through a tab Push/Pull, read from the time fraction each
/// frame draws. Forward switches move in, backward ones pull back. An
/// interrupting switch starts from the dolly shown; a switch that also flies
/// the world to another place adds none (no double zoom).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SwitchDolly {
    key: Option<usize>,
    from: f32,
    amplitude: f32,
    shown: f32,
    release: Option<(f64, f32)>,
}

impl SwitchDolly {
    /// `switch`: the running switch's identity, linear time fraction (0 while it
    /// waits) and direction; `travelling`: the world started a flight for
    /// it; `now`: monotonic seconds. Returns the wall zoom factor.
    pub fn sample(&mut self, switch: Option<(usize, f32, f32)>, travelling: bool, now: f64) -> f32 {
        let octaves = match switch {
            Some((key, phase, direction)) => {
                if self.key != Some(key) {
                    self.key = Some(key);
                    self.from = self.shown;
                    self.amplitude = if travelling { 0. } else { DOLLY_OCTAVES * direction.signum() };
                }
                self.release = None;
                let carried = self.from * (1. - smoothstep(phase));
                let weight = bump(phase);
                // Blend toward a shared peak on repeated pushes or pulls.
                // Reversals already cancel the carried zoom as they cross rest.
                if self.from * self.amplitude > 0. {
                    carried * (1. - weight) + self.amplitude * weight
                } else {
                    carried + self.amplitude * weight
                }
            }
            None => {
                self.key = None;
                if self.shown.abs() < 1e-6 {
                    self.release = None;
                    0.
                } else {
                    let (start, value) = *self.release.get_or_insert((now, self.shown));
                    let t = ((now - start) / DOLLY_RELEASE) as f32;
                    if t >= 1. {
                        self.release = None;
                        0.
                    } else {
                        value * (1. - smoothstep(t))
                    }
                }
            }
        };
        self.shown = octaves;
        2_f32.powf(octaves)
    }

    /// Still away from rest.
    pub fn moving(&self) -> bool {
        self.key.is_some() || self.shown.abs() >= 1e-6
    }
}

/// How far `at` has come from `start` toward `target` along their line: 0
/// at the start, 1 on arrival (1 when they coincide). A camera's measured
/// progress, so a blend keyed to it keeps that camera's timing exactly.
pub fn progress_along(start: Vec3, target: Vec3, at: Vec3) -> f32 {
    let way = target - start;
    let length = way.length_squared();
    if length < 1e-12 { 1. } else { (at - start).dot(way) / length }
}

/// Carries the world from where a fit began to its target, by the fit's own
/// eased weight. A new fit (new `key`) starts from the follow shown.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FollowBlend<K> {
    key: Option<K>,
    from: Follow,
    shown: Follow,
}

impl<K> Default for FollowBlend<K> {
    fn default() -> Self {
        Self { key: None, from: Follow::REST, shown: Follow::REST }
    }
}

impl<K: Copy + PartialEq> FollowBlend<K> {
    pub fn sample(&mut self, motion: Option<(K, f32)>, target: Follow) -> Follow {
        self.sample_about(motion, target, Vec2::ZERO)
    }

    /// Interpolate the projected centre separately from log zoom. A centred
    /// zoom must never pan sideways on the way to the next session.
    pub fn sample_about(&mut self, motion: Option<(K, f32)>, target: Follow, centre: Vec2) -> Follow {
        let shown = match motion {
            Some((key, weight)) => {
                if self.key != Some(key) {
                    self.key = Some(key);
                    self.from = self.shown;
                }
                let mut value = self.from.blend(target, weight);
                if weight > 0. && weight < 1. && self.from != target && centre != Vec2::ZERO {
                    value.offset = self.from.apply(centre).lerp(target.apply(centre), weight) - centre * value.zoom;
                }
                value
            }
            None => {
                self.key = None;
                target
            }
        };
        self.shown = shown;
        shown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORIGIN: Vec2 = Vec2::new(0., 40.);

    fn close(a: Vec2, b: Vec2) -> bool {
        (a - b).length() < 1e-3
    }

    /// Project `point` through a camera at `eye` (looking -Z, up +Y) onto a
    /// canvas `size` centred at `centre`, vertical half tangent `tan`.
    fn screen(eye: Vec3, point: Vec3, tan: f32, size: Vec2, centre: Vec2) -> Vec2 {
        let d = point - eye;
        let depth = -d.z;
        let px = size.y / (2. * tan);
        centre + Vec2::new(d.x, -d.y) / depth * px
    }

    #[test]
    fn terminal_projection_keeps_the_full_zoom_and_pan_beyond_scenery_limits() {
        use crate::{Pose, camera_motion::Frame, world_sheet::{Wall, sheet_point, sheet_to_screen}};
        let frame = Frame {
            transform: Pose::from_translation(Vec3::new(2., 4., -1.)).looking_to(Vec3::new(1., -0.2, -1.), Vec3::Y),
            rect: [-0.6, -0.6, 1.2, 1.2],
        };
        let area = [120., 40., 1600., 900.];
        let centre = Vec2::new(920., 490.);
        let base = Wall::resting(frame, 4., 16. / 9.);
        for zoom in [0.075, 0.25, 1., 3.] {
            let follow = Follow { zoom, offset: centre * (1. - zoom) + Vec2::new(330., -120.) };
            let (camera, depth) = terminal_camera(frame, 4., area, follow);
            assert_eq!(camera.transform.rotation, frame.transform.rotation);
            assert!((depth * zoom - 4.).abs() < 1e-5);
            let map = sheet_to_screen(base, camera, [1600., 900.]).unwrap();
            for uv in [[0.5, 0.5], [0.75, 0.25]] {
                let pixel = Vec2::from(sheet_point(map, uv, 0.01).unwrap()) + Vec2::new(120., 40.);
                let rest = Vec2::new(120. + uv[0] * 1600., 40. + uv[1] * 900.);
                assert!(pixel.distance(follow.apply(rest)) < 0.005, "{zoom} {pixel:?}");
            }
        }
    }

    #[test]
    fn a_framed_terminal_eye_gives_the_same_scenery_as_workspace_navigation() {
        let centre = Vec2::new(800., 450.);
        let rest = Vec3::new(4., 2., -18.);
        let forward = Vec3::new(-1., 0.1, 0.4).normalize();
        let right = forward.cross(Vec3::Y).normalize();
        let up = right.cross(forward);
        for zoom in [0.075, 0.25, 0.7, 1., 1.3, 3.] {
            for offset in [Vec2::ZERO, Vec2::new(900., -90.), Vec2::new(-4000., 1800.)] {
                let follow = Follow { zoom, offset };
                let expected = follow_eye(rest, forward, up, 4., 0.5, 900., centre, follow, REACH);
                let pan = follow.lateral(centre) * (4. / 900.);
                let terminal = rest + forward * (4. - 4. / zoom) + right * pan.x - up * pan.y;
                let actual = scenery_eye(rest, forward, terminal, 4.);
                assert!(expected.distance(actual) < 0.001, "{zoom} {offset:?} {expected:?} {actual:?}");
            }
        }
    }

    #[test]
    fn rest_moves_nothing() {
        let view = (0.8, 120., 30.);
        let follow = Follow::between(view, view, ORIGIN);
        assert_eq!(follow.zoom, 1.);
        assert!(close(follow.offset, Vec2::ZERO));
        let eye = follow_eye(Vec3::ZERO, Vec3::NEG_Z, Vec3::Y, 5., 0.4, 900., Vec2::new(700., 450.), follow, REACH);
        assert!(eye.length() < 1e-5);
    }

    #[test]
    fn the_map_moves_canvas_points_as_the_panes() {
        let (rest, shown) = ((1., 100., 50.), (0.5, 300., 120.));
        let follow = Follow::between(rest, shown, ORIGIN);
        for canvas in [Vec2::ZERO, Vec2::new(400., 300.), Vec2::new(-80., 900.)] {
            let at = |(s, x, y): (f32, f32, f32)| Vec2::new(x, y) + canvas * s + ORIGIN;
            assert!(close(follow.apply(at(rest)), at(shown)));
        }
    }

    /// The drift guard: a dock toggle refits both views by the same fit.
    #[test]
    fn the_follow_does_not_depend_on_the_fit_both_views_share() {
        let compose = |nav: (f32, [f32; 2]), fit: (f32, f32, f32)| {
            crate::main_detent::compose_view(nav.0, nav.1, fit)
        };
        let nav = (0.6, [140., -30.]);
        let mut seen: Option<(f32, Vec2)> = None;
        for fit in [(1., 0., 0.), (0.8, 220., 64.), (1.3, -50., 12.)] {
            let follow = Follow::between(fit, compose(nav, fit), ORIGIN);
            let centre = Vec2::new(640., 420.);
            let lateral = follow.lateral(centre);
            if let Some((zoom, side)) = seen {
                assert!((follow.zoom - zoom).abs() < 1e-6);
                assert!(close(lateral, side));
            }
            seen = Some((follow.zoom, lateral));
        }
    }

    /// The wall point the panes show at the centre is centred, the wall
    /// zooms by the (bounded) pane zoom, and nearer scenery moves more.
    #[test]
    fn the_wall_moves_with_the_panes_and_nearer_scenery_moves_more() {
        let (size, tan, distance) = (Vec2::new(1280., 800.), 0.45, 6.);
        let centre = ORIGIN + size * 0.5;
        let follow = Follow::between((1., 0., 0.), (0.9, 40., -25.), ORIGIN);
        let eye = follow_eye(Vec3::ZERO, Vec3::NEG_Z, Vec3::Y, distance, tan, size.y, centre, follow, REACH);
        let zoom = bounded_zoom(follow.zoom, REACH);
        assert_eq!(zoom, follow.zoom, "ordinary navigation is followed exactly");
        let unit = 2. * tan * distance / size.y;
        let on_wall = |pixel: Vec2| {
            let rest = pixel - centre;
            Vec3::new(rest.x * unit, -rest.y * unit, -distance)
        };
        let at_centre = (centre - follow.offset) / follow.zoom;
        let wall = on_wall(at_centre);
        assert!(close(screen(eye, wall, tan, size, centre), centre));
        for pixel in [centre + Vec2::new(300., -200.), centre + Vec2::new(-500., 310.)] {
            let shown = screen(eye, on_wall(pixel), tan, size, centre);
            assert!(close(shown, centre + (pixel - at_centre) * zoom), "{pixel}");
        }
        // Parallax: nearer points move farther on screen than wall points.
        let moved = |p: Vec3| (screen(eye, p, tan, size, centre) - screen(Vec3::ZERO, p, tan, size, centre)).length();
        let near = Vec3::new(1., 0.5, -distance * 0.5);
        let far = Vec3::new(1., 0.5, -distance * 3.);
        assert!(moved(near) > moved(wall_of(near, distance)) && moved(wall_of(near, distance)) > moved(far));
    }

    fn wall_of(p: Vec3, distance: f32) -> Vec3 {
        Vec3::new(p.x, p.y, -distance)
    }

    #[test]
    fn deep_zoom_out_pulls_back_smoothly_and_boundedly() {
        let mut last = 1.;
        for step in 1..200 {
            let zoom = 1. / (1. + step as f32 * 0.1);
            let shown = bounded_zoom(zoom, REACH);
            assert!(shown <= last && shown > 1. / (1. + REACH.back), "monotonic and bounded at {zoom}");
            last = shown;
        }
        // Slope 1 at rest: small navigation is followed exactly.
        let d = 1e-3;
        let slope = (bounded_zoom(1. + d, REACH).ln() - bounded_zoom(1. - d, REACH).ln()) / ((1. + d).ln() - (1. - d).ln());
        assert!((slope - 1.).abs() < 1e-3);
        // Extremes stay finite and within the limits (f32 tanh may round onto them).
        let near = 1. / (1. - REACH.forward);
        for zoom in [50., 1e6, f32::MAX] {
            let shown = bounded_zoom(zoom, REACH);
            assert!(shown.is_finite() && shown > 1. && shown <= near * (1. + 1e-6), "{zoom}: {shown}");
        }
        for zoom in [1e-3, 1e-9, 0., f32::MIN_POSITIVE] {
            let shown = bounded_zoom(zoom, REACH);
            assert!(shown.is_finite() && shown < 1. && shown >= (1. + REACH.back).recip() * (1. - 1e-6), "{zoom}: {shown}");
        }
    }

    #[test]
    fn every_deep_zoom_octave_moves_the_retained_camera() {
        let centre = Vec2::new(640., 360.);
        let mut last = 0.;
        for n in 1..=10 {
            let follow = Follow::REST.dolly(2_f32.powi(-n), centre);
            let eye = follow_eye(Vec3::ZERO, Vec3::NEG_Z, Vec3::Y, 1., 0.5, 720., centre, follow, REACH);
            if follow.zoom >= crate::main_detent::MIN_ZOOM {
                assert!(((1. + eye.z) * follow.zoom - 1.).abs() < 1e-5);
            }
            assert!(eye.z > last + 0.01 && eye.z < REACH.back, "octave {n}: {eye:?}");
            assert!(eye.truncate().length() < 1e-4);
            last = eye.z;
        }
    }

    #[test]
    fn panning_stays_continuous_at_every_zoom() {
        let centre = Vec2::new(640., 400.);
        let unit = 2. * 0.4 * 5. / 800.;
        for zoom in [0.05, 0.3, 1., 2.5] {
            let follow = |x: f32| Follow::between((1., 0., 0.), (zoom, x, 0.), ORIGIN);
            let eye = |x: f32| follow_eye(Vec3::ZERO, Vec3::NEG_Z, Vec3::Y, 5., 0.4, 800., centre, follow(x), REACH);
            let mut last = eye(-400.);
            for x in (-399..400).map(|x| x as f32) {
                let next = eye(x);
                let step = next - last;
                assert!(step.x < 0. && step.length() < unit * 1.01 / zoom.min(1.), "zoom {zoom} at {x}: {step}");
                last = next;
            }
        }
        // Ordinary navigation pans exactly: uniform steps.
        let follow = |x: f32| Follow::between((1., 0., 0.), (0.8, x, 0.), ORIGIN);
        let eye = |x: f32| follow_eye(Vec3::ZERO, Vec3::NEG_Z, Vec3::Y, 5., 0.4, 800., centre, follow(x), REACH);
        let (a, b, c) = (eye(0.), eye(1.), eye(2.));
        assert!(((b - a) - (c - b)).length() < 1e-5);
    }

    /// Deep zoom-out about a corner: the world keeps that corner fixed as
    /// the panes do, pulling back no farther than its reach, instead of
    /// flying sideways to centre a wall point the bounded camera cannot reach.
    #[test]
    fn deep_zoom_keeps_the_fixed_point_and_a_bounded_sideways_move() {
        let (size, tan, distance) = (Vec2::new(1280., 800.), 0.45, 4.);
        let centre = size * 0.5;
        let follow = Follow { zoom: 0.05, offset: Vec2::ZERO };
        let eye = follow_eye(Vec3::ZERO, Vec3::NEG_Z, Vec3::Y, distance, tan, size.y, centre, follow, REACH);
        let zoom = bounded_zoom(follow.zoom, REACH);
        assert_eq!(zoom, follow.zoom);
        assert!((eye.z - distance * (1. / zoom - 1.)).abs() < 1e-4 && eye.z <= distance * REACH.back);
        let sideways = eye.x.hypot(eye.y);
        assert!(sideways <= distance * REACH.side / zoom, "{sideways}");
        // The fixed point (the window corner) stays where it was.
        let unit = 2. * tan * distance / size.y;
        let corner = Vec3::new(-centre.x * unit, centre.y * unit, -distance);
        assert!(close(screen(eye, corner, tan, size, centre), Vec2::ZERO));
        // A long pan alone moves the camera sideways at most its reach.
        let far = Follow { zoom: 1., offset: Vec2::new(-1e5, 0.) };
        let eye = follow_eye(Vec3::ZERO, Vec3::NEG_Z, Vec3::Y, distance, tan, size.y, centre, far, REACH);
        assert!(eye.x > 0. && eye.x <= distance * REACH.side && eye.z.abs() < 1e-6);
    }

    /// Tall screens: the move per pixel uses the vertical field and height,
    /// so a horizontal pan matches the panes for any aspect.
    #[test]
    fn tall_and_wide_canvases_pan_the_wall_by_the_same_pixels() {
        for size in [Vec2::new(390., 844.), Vec2::new(1600., 900.)] {
            let centre = size * 0.5;
            let follow = Follow::between((1., 0., 0.), (1., 37., 0.), Vec2::ZERO);
            let tan = 0.6;
            let distance = 4.;
            let eye = follow_eye(Vec3::ZERO, Vec3::NEG_Z, Vec3::Y, distance, tan, size.y, centre, follow, REACH);
            let wall = Vec3::new(0., 0., -distance);
            assert!(close(screen(eye, wall, tan, size, centre) - screen(Vec3::ZERO, wall, tan, size, centre), Vec2::new(37., 0.)));
        }
    }

    #[test]
    fn the_overscanned_image_is_compensated_at_rest_and_always_covers() {
        let bounds = [0., 40., 1170., 2532.];
        let rect = image_rect(bounds, Follow::REST);
        let grown = [
            bounds[0] - bounds[2] * (OVERSCAN - 1.) * 0.5,
            bounds[1] - bounds[3] * (OVERSCAN - 1.) * 0.5,
            bounds[2] * OVERSCAN,
            bounds[3] * OVERSCAN,
        ];
        for i in 0..4 {
            assert!((rect[i] - grown[i]).abs() < 1e-2, "{rect:?} vs {grown:?}");
        }
        for zoom in [0.02, 0.5, 0.9, 1., 1.4, 6.] {
            for pan in [-5000., -300., 0., 120., 9000.] {
                let follow = Follow::between((1., 0., 0.), (zoom, pan, -pan * 0.5), Vec2::new(0., 40.));
                let [x, y, w, h] = image_rect(bounds, follow);
                assert!(x <= bounds[0] + 1e-2 && y <= bounds[1] + 1e-2, "{zoom} {pan}");
                assert!(x + w >= bounds[0] + bounds[2] - 1e-2 && y + h >= bounds[1] + bounds[3] - 1e-2, "{zoom} {pan}");
            }
        }
    }

    #[test]
    fn the_image_moves_like_the_wall_near_rest() {
        let bounds = [0., 0., 1000., 800.];
        let centre = Vec2::new(500., 400.);
        let follow = Follow::between((1., 0., 0.), (0.97, 10., -6.), Vec2::ZERO);
        let [x, y, w, h] = image_rect(bounds, follow);
        assert!((w / (bounds[2] * OVERSCAN) - follow.zoom).abs() < 1e-5);
        assert!((h / (bounds[3] * OVERSCAN) - follow.zoom).abs() < 1e-5);
        // The rest image's centre (the wall's centre) goes where the panes put it.
        let expected = follow.apply(centre);
        let shown = Vec2::new(x + w * 0.5, y + h * 0.5);
        assert!((shown - expected).length() < 1e-3, "{shown} vs {expected}");
    }

    #[test]
    fn the_switch_dolly_starts_and_ends_at_rest_with_zero_speed() {
        let mut dolly = SwitchDolly::default();
        let at = |dolly: &mut SwitchDolly, phase: f32| dolly.sample(Some((1, phase, 1.)), false, 0.).log2();
        assert_eq!(at(&mut dolly, 0.), 0.);
        // Zero speed at both ends: the slope from an end shrinks with the step.
        let slope = |dolly: &mut SwitchDolly, end: f32, step: f32| (at(dolly, (end - step).abs()) / step).abs();
        assert!(slope(&mut dolly, 0., 0.001) < 0.2 * slope(&mut dolly, 0., 0.01));
        assert!((at(&mut dolly, 0.5) - DOLLY_OCTAVES).abs() < 1e-6, "forward moves in");
        assert!(slope(&mut dolly, 1., 0.001) < 0.2 * slope(&mut dolly, 1., 0.01));
        assert_eq!(at(&mut dolly, 1.), 0.);
        let mut back = SwitchDolly::default();
        assert!(back.sample(Some((2, 0.5, -1.)), false, 0.) < 1., "backward pulls back");
    }

    #[test]
    fn an_interrupting_switch_continues_from_the_dolly_shown() {
        let mut dolly = SwitchDolly::default();
        let mid = dolly.sample(Some((1, 0.4, 1.)), false, 0.);
        // The next switch waits (phase 0), then runs: no jump either time.
        assert_eq!(dolly.sample(Some((2, 0., -1.)), false, 0.1), mid);
        let next = dolly.sample(Some((2, 0.02, -1.)), false, 0.12);
        assert!((next.log2() - mid.log2()).abs() < 0.01);
        assert_eq!(dolly.sample(Some((2, 1., -1.)), false, 0.5), 1.);
    }

    #[test]
    fn repeated_tab_switches_do_not_stack_dolly_zoom() {
        for direction in [-1., 1.] {
            for ms in [16, 42, 84, 126, 168, 210, 252, 336] {
                let mut camera = SwitchDolly::default();
                let mut zoom = 1.;
                for id in 0..30 {
                    let now = (id * ms) as f64 / 1000.;
                    let sample = |camera: &mut SwitchDolly, t: f32| {
                        camera.sample(Some((id, t, direction)), false, now + 0.42 * f64::from(t))
                    };
                    assert_eq!(sample(&mut camera, 0.), zoom);
                    zoom = sample(&mut camera, ms as f32 / 420.);
                    assert!(zoom.log2().abs() <= DOLLY_OCTAVES + 1e-6, "{id} at {ms}ms: {zoom}");
                }
                assert_eq!(camera.sample(Some((29, 1., direction)), false, 20.), 1.);
            }
        }
    }

    #[test]
    fn a_dolly_cut_short_eases_back_and_a_flight_adds_none() {
        let mut dolly = SwitchDolly::default();
        let mid = dolly.sample(Some((1, 0.5, 1.)), false, 0.).log2();
        let first = dolly.sample(None, false, 1.).log2();
        assert!((first - mid).abs() < 1e-6, "no jump when the switch is dropped");
        assert!(dolly.sample(None, false, 1. + DOLLY_RELEASE * 0.5).log2() < mid);
        assert_eq!(dolly.sample(None, false, 1. + DOLLY_RELEASE), 1.);
        assert!(!dolly.moving());
        let mut flying = SwitchDolly::default();
        assert_eq!(flying.sample(Some((3, 0.5, 1.)), true, 0.), 1., "the flight already moves the world");
    }

    /// A tab glide flies the canvas camera from the departing view to the
    /// arriving one, typing zoom included at both ends. The world blends from
    /// its deliberate follow to the arriving deliberate one by the glide's
    /// measured progress: it never takes on the typing zoom, so it neither
    /// jumps at the start nor at the landing.
    #[test]
    fn a_glide_moves_the_world_by_the_deliberate_change_only() {
        let (from, to) = (Vec3::new(0., 0., 1.), Vec3::new(300., -40., 2.));
        let typing = Vec3::new(25., 10., -0.3);
        let departing = Follow { zoom: 0.6, offset: Vec2::new(120., 40.) };
        let arriving = Follow::REST;
        let mut blend = FollowBlend::default();
        assert_eq!(blend.sample(None, departing), departing);
        let mut last = departing;
        for step in 0..=20 {
            let t = step as f32 / 20.;
            let ease = t * t * t * (t * (6. * t - 15.) + 10.);
            // The shown camera carries the typing offset: it cancels out of the progress.
            let start = from + typing;
            let target = to + typing;
            let at = start + (target - start) * ease;
            let progress = progress_along(start, target, at);
            assert!((progress - ease).abs() < 1e-5);
            let shown = blend.sample(Some((1_u8, progress)), arriving);
            assert!((shown.zoom.ln() - last.zoom.ln()).abs() < 0.12, "no jump at {t}");
            assert!((shown.offset - last.offset).length() < 25., "no jump at {t}");
            last = shown;
        }
        assert!((last.zoom - 1.).abs() < 1e-6 && last.offset.length() < 1e-4, "lands on the deliberate view");
        assert_eq!(blend.sample(None, arriving), arriving, "and stays there with no glide");
        assert_eq!(progress_along(from, from, to), 1., "a glide that goes nowhere has arrived");
    }

    #[test]
    fn a_session_switch_does_not_pan_during_a_centred_zoom() {
        let mut blend = FollowBlend::default();
        let centre = Vec2::new(754., 351.);
        let from = Follow::REST.dolly(0.05, centre);
        blend.sample(None, from);
        for step in 0..=100 {
            let view = blend.sample_about(Some((1, step as f32 / 100.)), Follow::REST, centre);
            assert!(close(view.apply(centre), centre));
        }
    }

    #[test]
    fn a_fit_carries_the_follow_from_where_it_began() {
        let mut blend = FollowBlend::default();
        let zoomed = Follow { zoom: 0.5, offset: Vec2::new(200., 100.) };
        assert_eq!(blend.sample(None, zoomed), zoomed);
        // The fit returns to rest: it starts at the follow shown.
        let start = blend.sample(Some((7_u32, 0.)), Follow::REST);
        assert!((start.zoom - zoomed.zoom).abs() < 1e-6 && close(start.offset, zoomed.offset));
        let half = blend.sample(Some((7, 0.5)), Follow::REST);
        assert!((half.zoom - 0.5_f32.sqrt()).abs() < 1e-5);
        assert_eq!(blend.sample(Some((7, 1.)), Follow::REST), Follow::REST);
        assert_eq!(blend.sample(None, Follow::REST), Follow::REST);
    }
}
