//! Rules that past bugs broke, checked over many generated inputs.
use graffitty_scene_core::fling::ScrollMotion;
use graffitty_scene_core::floating_buttons::{Rect, solve};
use graffitty_scene_core::glam::Vec2;
use graffitty_scene_core::return_lanes::{Wire, plan};
use graffitty_scene_core::scroll::{ElasticConfig, ElasticGesture, ScrollGesture, Scroller};

/// A small seeded generator, so a failing round can be run again.
struct Random(u64);
impl Random {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 33) % n
    }
    fn between(&mut self, low: f32, high: f32) -> f32 {
        low + (high - low) * self.below(1 << 20) as f32 / (1 << 20) as f32
    }
}

/// A flick leaves at the finger's speed, however far apart its moves arrive.
/// What the finger did before a pause does not count.
#[test]
fn a_flick_leaves_at_the_finger_speed_at_any_move_rate() {
    let mut random = Random(20261203);
    for round in 0..4000 {
        let mut motion = ScrollMotion::default();
        let mut now = round * 10_000;
        motion.begin(now);
        if random.below(2) == 0 {
            // An earlier, faster drag. Then the finger rests.
            for _ in 0..1 + random.below(5) {
                now += 8;
                motion.track(Vec2::new(random.between(-60., 60.), random.between(-60., 60.)), now);
            }
            now += 40 + random.below(300) as i64;
            motion.track(Vec2::splat(0.5), now);
        }
        let angle = random.between(0., std::f32::consts::TAU);
        let velocity = Vec2::from_angle(angle) * random.between(80., 3000.);
        // Slow frames deliver moves up to 79 ms apart.
        let slowest = [9, 20, 45, 79][random.below(4) as usize];
        let mut gaps = Vec::new();
        for _ in 0..2 + random.below(6) {
            let gap = 8 + random.below(slowest - 7) as i64;
            now += gap;
            gaps.push(gap);
            motion.track(velocity * (gap as f32 / 1000.), now);
        }
        motion.release(now + 1);
        let error = motion.velocity().distance(velocity);
        assert!(error <= velocity.length() * 0.05 + 1.,
            "round {round}: moves {gaps:?} ms apart at {velocity} left at {}", motion.velocity());
    }
}

/// A fling that reaches an edge always bounces, by whatever fraction of a
/// pixel its last frame crosses, and then comes to rest.
#[test]
fn a_fling_into_an_edge_always_bounces_and_settles() {
    let mut random = Random(20261221);
    for round in 0..2000 {
        let sign = if random.below(2) == 0 { -1. } else { 1. };
        let max = 1500.;
        let bounds = f64::from(random.between(200., 1200.));
        let speed = f64::from(random.between(600., 6000.));
        let frame = f64::from(random.between(0.005, 0.034));
        let step = speed * frame;
        // Half the rounds cross by less than one pixel.
        let widest = if random.below(2) == 0 { 1. } else { step as f32 };
        let crossed = f64::from(random.between(0.01, widest)).min(step);
        let frames = 1 + random.below(20);
        let edge = if sign < 0. { 0. } else { max };
        let at_edge = Scroller { offset: edge, max, bounds };
        let mut band = ElasticGesture::new(ElasticConfig::DIRECT_TOUCH);
        // Far starts are clamped by the content, so keep the run inside it.
        let frames = frames.min(((max - 1.) / step) as u64).max(1);
        let mut offset = edge - sign * (frames as f64 * step - crossed);
        let mut now = 0.;
        for i in 0..=frames {
            now = i as f64 * frame;
            let gesture = ScrollGesture { began: i == 0, momentum: true, time: Some(now), ..Default::default() };
            offset = band.scroll(offset, max, bounds, if i == 0 { 0. } else { sign * step }, Some(gesture), now);
        }
        assert_eq!(offset, edge, "round {round}");
        let mut peak: f64 = 0.;
        let mut later = now;
        while later < now + 3. {
            band.tick(later, at_edge, true);
            peak = peak.max(band.elastic.stretch() * sign);
            later += frame;
        }
        assert!(peak > 2., "round {round}: {speed:.0} px/s crossed by {crossed:.2} px and stretched only {peak:.2} px");
        assert!(!band.needs_tick() && band.elastic.stretch() == 0., "round {round}: the band never settled");
    }
}

/// The only return wire into an input arrives level with it, whatever other
/// wires the graph has. A wire leaving a neighbour's output right in front of
/// the input is the one exception.
#[test]
fn a_single_return_wire_arrives_level() {
    let mut random = Random(20261229);
    for round in 0..2000 {
        let input = Vec2::new(random.between(-500., 500.), random.between(-500., 500.));
        let wire = |key: String, source: Vec2, target: Vec2, bottom: f32| Wire { key, source, target, bottom };
        let source = input + Vec2::new(random.between(200., 2000.), random.between(-600., 600.));
        let mut wires = vec![wire("single".into(), source, input, input.y.max(source.y) + 300.)];
        for i in 0..random.below(4) {
            let from = input - Vec2::new(random.between(300., 2000.), random.between(-600., 600.));
            wires.push(wire(format!("forward{i}"), from, input, input.y.max(from.y) + 300.));
        }
        for i in 0..random.below(5) {
            let from = Vec2::new(random.between(-3000., 3000.), random.between(-1500., 1500.));
            let to = from - Vec2::new(random.between(200., 2000.), random.between(-600., 600.));
            let faces = (from.y - input.y).abs() <= 70. && from.x < input.x && from.x > input.x - 100.;
            if !faces {
                wires.push(wire(format!("other{i}"), from, to, from.y.max(to.y) + 300.));
            }
        }
        // The plan must not depend on the order of the wires either.
        let at = random.below(wires.len() as u64) as usize;
        wires.swap(0, at);
        let (lanes, _) = plan(&wires);
        assert_eq!(lanes[at].unwrap().arrival, 0, "round {round}: {wires:?}");
    }
}

/// Buttons that fit side by side stay on their row, on any phone width.
/// Sizes are in quarter pixels, which add up without rounding.
#[test]
fn buttons_that_fit_one_row_stay_on_it() {
    let mut random = Random(20261230);
    let mut quarters = |low: u64, high: u64| (low * 4 + random.below((high - low) * 4)) as f32 / 4.;
    let mut tight = 0;
    for round in 0..4000 {
        let width = quarters(330, 480);
        let y = quarters(300, 900);
        let size = 52.;
        let pair = quarters(40, 60) * 2.;
        // Two buttons at the right edge, and a pair in the middle.
        let last = Rect::new([width - 60., y], [size, size]);
        let next = Rect::new([last.x - size - quarters(4, 12), y], [size, size]);
        let middle = Rect::new([(width - pair) / 2., y], [pair, size]);
        // Room for the pair, the gap and the left margin.
        if next.x - 12. - pair < 8. || middle.x + pair > next.x {
            continue;
        }
        tight += usize::from(middle.x + pair + 12. > next.x);
        let mut homes = vec![(0, last), (1, middle), (2, next)];
        homes.rotate_left(round % 3);
        let canvas = [width, y + 60.];
        let placed = solve(&homes, canvas, canvas, Rect::new([8., 8.], [width - 16., y + 44.]));
        assert_eq!(placed.len(), 3);
        for (id, at) in &placed {
            assert_eq!(at[1], y, "round {round}: button {id} left its row, {width} wide: {homes:?} became {placed:?}");
        }
    }
    assert!(tight > 100, "only {tight} rounds had to make room");
}
