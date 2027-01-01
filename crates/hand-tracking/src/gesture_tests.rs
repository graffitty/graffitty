//! Synthetic hands: a right-hand skeleton in metres (palm toward the camera,
//! fingers up, thumb toward the left of a mirrored frame), mirrored for the
//! left hand, turned and placed in the frame.

use super::*;

const FPS: f64 = 30.0;
/// Metres → frame heights for a hand at arm's length.
const SCALE: f32 = 2.2;

type V3 = [f32; 3];
type M3 = [[f32; 3]; 3];

fn rx(deg: f32) -> M3 {
    let (s, c) = deg.to_radians().sin_cos();
    [[1.0, 0.0, 0.0], [0.0, c, -s], [0.0, s, c]]
}
fn ry(deg: f32) -> M3 {
    let (s, c) = deg.to_radians().sin_cos();
    [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]]
}
fn rz(deg: f32) -> M3 {
    let (s, c) = deg.to_radians().sin_cos();
    [[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]]
}
fn mul(a: M3, b: M3) -> M3 {
    std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|k| a[i][k] * b[k][j]).sum()))
}
fn apply(m: M3, p: V3) -> V3 {
    std::array::from_fn(|i| (0..3).map(|k| m[i][k] * p[k]).sum())
}

const TOWARD_CAMERA: fn() -> M3 = || rx(0.0);
/// The back of the hand to the camera.
fn back() -> M3 {
    ry(180.0)
}

const MCP: [V3; 4] = [
    [-0.025, -0.085, 0.0],
    [-0.005, -0.09, 0.0],
    [0.013, -0.085, 0.0],
    [0.03, -0.075, 0.0],
];

fn finger(base: V3, extended: bool, len: f32) -> [V3; 4] {
    let at = |dy: f32, dz: f32| [base[0], base[1] + dy, base[2] + dz];
    if extended {
        [
            base,
            at(-0.04 * len, 0.0),
            at(-0.065 * len, 0.0),
            at(-0.087 * len, 0.0),
        ]
    } else {
        [base, at(-0.025, -0.02), at(-0.01, -0.04), at(0.015, -0.035)]
    }
}

/// Test hand shapes. Each reads as one [`Pose`]; a middle-finger pinch is a
/// [`Pose::Pinch`] like the index one.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Shape {
    Open,
    Fist,
    Point,
    ThumbIndex,
    MiddlePoint,
    Two,
    Pinch,
    PinchMiddle,
    Three,
}

impl Shape {
    fn pose(self) -> Pose {
        match self {
            Shape::Open => Pose::Open,
            Shape::Fist => Pose::Fist,
            Shape::Point | Shape::MiddlePoint | Shape::ThumbIndex => Pose::Point,
            Shape::Two => Pose::Two,
            Shape::Pinch | Shape::PinchMiddle => Pose::Pinch,
            Shape::Three => Pose::Three,
        }
    }
}

impl From<Pose> for Shape {
    fn from(pose: Pose) -> Shape {
        match pose {
            Pose::Open => Shape::Open,
            Pose::Fist => Shape::Fist,
            Pose::Point => Shape::Point,
            Pose::ThumbIndex => Shape::ThumbIndex,
            Pose::Two => Shape::Two,
            Pose::Pinch => Shape::Pinch,
            Pose::Three => Shape::Three,
            Pose::Other => panic!("no test shape for Other"),
        }
    }
}

fn skeleton(pose: Shape) -> [V3; 21] {
    let mut p = [[0.0; 3]; 21];
    let open_thumb = [
        [-0.02, -0.02, -0.005],
        [-0.04, -0.04, -0.01],
        [-0.055, -0.06, -0.015],
        [-0.065, -0.08, -0.02],
    ];
    let tucked_thumb = [
        [-0.02, -0.02, -0.005],
        [-0.03, -0.04, -0.02],
        [-0.02, -0.055, -0.035],
        [-0.005, -0.06, -0.04],
    ];
    let up: [bool; 4] = match pose {
        Shape::Open => [true; 4],
        Shape::Point | Shape::ThumbIndex => [true, false, false, false],
        Shape::Two => [true, true, false, false],
        Shape::MiddlePoint => [false, true, false, false],
        Shape::PinchMiddle => [true, false, false, false],
        Shape::Three => [true, true, true, false],
        _ => [false; 4],
    };
    let thumb = if matches!(pose, Shape::Open | Shape::ThumbIndex) {
        open_thumb
    } else {
        tucked_thumb
    };
    p[1..5].copy_from_slice(&thumb);
    for (f, base) in MCP.iter().enumerate() {
        let len = if f == 3 { 0.8 } else { 1.0 };
        p[5 + f * 4..9 + f * 4].copy_from_slice(&finger(*base, up[f], len));
    }
    if pose == Shape::Pinch {
        p[6] = [-0.03, -0.115, -0.012];
        p[7] = [-0.038, -0.125, -0.03];
        p[8] = [-0.045, -0.115, -0.045];
        p[2] = [-0.04, -0.045, -0.015];
        p[3] = [-0.05, -0.08, -0.03];
        p[4] = [-0.048, -0.112, -0.04];
    }
    if pose == Shape::PinchMiddle {
        p[10] = [-0.012, -0.12, -0.012];
        p[11] = [-0.022, -0.13, -0.03];
        p[12] = [-0.032, -0.117, -0.045];
        p[2] = [-0.035, -0.045, -0.015];
        p[3] = [-0.04, -0.08, -0.03];
        p[4] = [-0.035, -0.114, -0.04];
    }
    // Three fingers up: the thumb reaches across the palm to the bent pinky.
    if pose == Shape::Three {
        p[2] = [-0.025, -0.04, -0.02];
        p[3] = [0.0, -0.05, -0.035];
        p[4] = [0.026, -0.058, -0.038];
    }
    p
}

/// A hand whose palm centre sits at `center` (frame heights), `size` times
/// its arm's-length size.
fn hand(side: Side, pose: impl Into<Shape>, turn: M3, center: V2, size: f32) -> Hand {
    let mirror = if side == Side::Left { -1.0 } else { 1.0 };
    let world = skeleton(pose.into()).map(|p| apply(turn, [p[0] * mirror, p[1], p[2]]));
    let palm = [0, 5, 9, 13, 17].iter().fold([0.0, 0.0], |a, &i| {
        [a[0] + world[i][0] / 5.0, a[1] + world[i][1] / 5.0]
    });
    let k = SCALE * size;
    let points = world.map(|p| {
        [
            center[0] + (p[0] - palm[0]) * k,
            center[1] + (p[1] - palm[1]) * k,
            p[2] * k,
        ]
    });
    Hand {
        side,
        points,
        world,
        score: 0.9,
    }
}

fn right(pose: impl Into<Shape>, turn: M3, center: V2) -> Hand {
    hand(Side::Right, pose, turn, center, 1.0)
}
fn left(pose: impl Into<Shape>, turn: M3, center: V2) -> Hand {
    hand(Side::Left, pose, turn, center, 1.0)
}

struct Sim {
    g: Gestures,
    frame: u64,
}

impl Sim {
    fn new() -> Self {
        Sim {
            g: Gestures::default(),
            frame: 0,
        }
    }
    fn now(&self) -> f64 {
        self.frame as f64 / FPS
    }
    /// Run for `secs`; `scene` gets the progress 0..1 through this stretch.
    fn play(&mut self, secs: f64, scene: impl Fn(f32) -> Vec<Hand>) -> Vec<Action> {
        let frames = (secs * FPS).round() as u64;
        let mut out = Vec::new();
        for i in 0..frames {
            self.frame += 1;
            let progress = (i + 1) as f32 / frames as f32;
            out.extend(self.g.update(&scene(progress), 1.0, self.now()));
        }
        out
    }
}

/// Shows each of these hands as an open palm where it is, so the next
/// point or ✌️ is a deliberate grab.
fn show_palms(sim: &mut Sim, hands: &[Hand]) {
    let palms: Vec<Hand> = hands
        .iter()
        .map(|h| {
            hand(
                h.side,
                Pose::Open,
                TOWARD_CAMERA(),
                [0, 5, 9, 13, 17].iter().fold([0.0, 0.0], |c, &i| {
                    [c[0] + h.points[i][0] / 5.0, c[1] + h.points[i][1] / 5.0]
                }),
                1.0,
            )
        })
        .collect();
    sim.play(0.2, |_| palms.clone());
}

fn lerp(a: V2, b: V2, k: f32) -> V2 {
    [a[0] + (b[0] - a[0]) * k, a[1] + (b[1] - a[1]) * k]
}

/// The newest value of an action that carries a running total.
fn latest(actions: &[Action], name: &str) -> Option<f32> {
    actions
        .iter()
        .rev()
        .find(|a| a.name() == name)
        .map(|a| a.xy()[0])
}

fn count(actions: &[Action], name: &str) -> usize {
    actions.iter().filter(|a| a.name() == name).count()
}
fn sum(actions: &[Action], name: &str) -> V2 {
    actions
        .iter()
        .filter(|a| a.name() == name)
        .fold([0.0, 0.0], |s, a| [s[0] + a.xy()[0], s[1] + a.xy()[1]])
}

fn pose(h: &Hand) -> Pose {
    features(h, 1.0, None).pose
}

#[test]
fn poses_read_from_the_fingertips_at_any_turn_and_from_either_side() {
    for side in [Side::Left, Side::Right] {
        for (name, turn) in [
            ("palm", TOWARD_CAMERA()),
            ("back", back()),
            ("turned 35", rz(35.0)),
            ("turned -35", rz(-35.0)),
            ("tilted 30", rx(30.0)),
            ("twisted 70", ry(70.0)),
            ("twisted -70", ry(-70.0)),
            ("twisted and tilted", mul(rx(25.0), ry(60.0))),
            ("back, turned 60", mul(rz(60.0), back())),
        ] {
            for shape in [
                Shape::Open,
                Shape::Fist,
                Shape::Point,
                Shape::Two,
                Shape::Pinch,
                Shape::PinchMiddle,
                Shape::Three,
            ] {
                let h = hand(side, shape, turn, [0.5, 0.5], 1.0);
                let tips = fingertips(&h, 1.0);
                assert_eq!(
                    pose(&h),
                    shape.pose(),
                    "{side:?} {name} {shape:?}: {tips:?}"
                );
            }
        }
    }
}

#[test]
fn a_fist_with_the_thumb_over_the_fingers_is_not_a_pinch() {
    // The back of a fist: the thumb lies across the folded index and middle.
    let mut h = right(Pose::Fist, back(), [0.5, 0.5]);
    h.points[4] = h.points[8];
    let tips = fingertips(&h, 1.0);
    assert!(tips.together(0, 1) && tips.together(0, 2), "{tips:?}");
    assert_eq!(pose(&h), Pose::Fist);
}

#[test]
fn a_middle_finger_bent_down_to_the_thumb_pinches_like_the_index() {
    // As recorded: the middle tip meets the thumb short of its knuckle's
    // reach while the index, ring and pinky stay up.
    for turn in [TOWARD_CAMERA(), back(), rz(35.0), ry(60.0)] {
        let mut h = right(Pose::Open, turn, [0.5, 0.5]);
        let lerp3 =
            |a: [f32; 3], b: [f32; 3], k: f32| std::array::from_fn(|i| a[i] + (b[i] - a[i]) * k);
        h.points[12] = lerp3(h.points[9], h.points[0], 0.2);
        h.points[4] = lerp3(h.points[12], h.points[3], 0.05);
        let tips = fingertips(&h, 1.0);
        assert!(tips.reach[2] < 1.0 && tips.together(0, 2), "{tips:?}");
        assert_eq!(pose(&h), Pose::Pinch, "{tips:?}");
    }
}

#[test]
fn a_flat_hand_with_the_fingers_together_is_open_not_a_fist() {
    let h = right(Pose::Open, TOWARD_CAMERA(), [0.5, 0.5]);
    let tips = fingertips(&h, 1.0);
    assert!(tips.together(1, 2), "the fingers touch: {tips:?}");
    assert_eq!(pose(&h), Pose::Open);
}

#[test]
fn sliding_an_open_hand_does_nothing() {
    let mut sim = Sim::new();
    sim.play(0.2, |_| {
        vec![right(Pose::Open, TOWARD_CAMERA(), [0.3, 0.5])]
    });
    let out = sim.play(0.4, |k| {
        vec![right(
            Pose::Open,
            TOWARD_CAMERA(),
            lerp([0.3, 0.5], [0.7, 0.5], k),
        )]
    });
    assert!(out.is_empty(), "{out:?}");
    assert_eq!(sim.g.mode(), "");
}

/// Where a synthetic hand acts: a point's fingertip, a pinch's thumb tip.
fn grip(h: &Hand) -> V2 {
    features(h, 1.0, None).grip
}

#[test]
fn a_point_counts_whichever_finger_the_model_calls_straight() {
    let mut h = right(Pose::Point, TOWARD_CAMERA(), [0.5, 0.5]);
    assert_eq!(grip(&h), fingertips(&h, 1.0).points[1]);
    // The model labels the pointing finger as the middle one: the same
    // pose, at the same fingertip.
    let tip = grip(&h);
    for i in 5..9 {
        h.points.swap(i, i + 4);
    }
    assert_eq!(pose(&h), Pose::Point);
    assert_eq!(grip(&h), tip);
}

#[test]
fn opening_the_hand_to_let_go_moves_nothing() {
    // Unfolding passes through other shapes for a frame or two while the
    // point still counts; those must not move the view or the pane.
    let opening = |sim: &mut Sim, side: Side, at: V2| {
        let mut out = Vec::new();
        for shape in [
            Shape::Fist,
            Shape::Fist,
            Shape::Open,
            Shape::Open,
            Shape::Open,
            Shape::Open,
        ] {
            out.extend(sim.play(1.0 / FPS, |_| {
                vec![hand(side, shape, TOWARD_CAMERA(), at, 1.0)]
            }));
        }
        out
    };
    let mut sim = Sim::new();
    let point = vec![left(Pose::Point, TOWARD_CAMERA(), [0.3, 0.5])];
    show_palms(&mut sim, &point);
    sim.play(0.3, |_| point.clone());
    assert_eq!(sim.g.mode(), "pan");
    let out = opening(&mut sim, Side::Left, [0.3, 0.5]);
    assert_eq!(count(&out, "pan"), 0, "{out:?}");
    assert_eq!(sim.g.mode(), "");

    let mut sim = Sim::new();
    let point = vec![right(Pose::Point, TOWARD_CAMERA(), [0.6, 0.5])];
    show_palms(&mut sim, &point);
    sim.play(0.3, |_| point.clone());
    assert_eq!(sim.g.mode(), "move");
    let out = opening(&mut sim, Side::Right, [0.6, 0.5]);
    assert_eq!(count(&out, "move"), 0, "{out:?}");
    assert_eq!(count(&out, "drop"), 1, "{out:?}");
}

#[test]
fn a_hand_that_comes_into_view_pointing_grabs_nothing() {
    for shape in [Shape::Point, Shape::Two] {
        for side in [Side::Left, Side::Right] {
            let mut sim = Sim::new();
            let out = sim.play(0.8, |k| {
                vec![hand(
                    side,
                    shape,
                    TOWARD_CAMERA(),
                    lerp([0.4, 0.5], [0.6, 0.3], k),
                    1.0,
                )]
            });
            assert!(out.is_empty(), "{side:?} {shape:?}: {out:?}");
            assert_eq!(sim.g.mode(), "");
        }
    }
    // A palm shown too long before the point does not count either.
    let mut sim = Sim::new();
    let point = vec![left(Pose::Point, TOWARD_CAMERA(), [0.3, 0.5])];
    show_palms(&mut sim, &point);
    sim.play(1.0, |_| vec![left(Pose::Fist, TOWARD_CAMERA(), [0.3, 0.5])]);
    sim.play(0.3, |_| point.clone());
    assert_eq!(sim.g.mode(), "");
}

#[test]
fn a_flicker_out_of_the_point_keeps_holding() {
    let mut sim = Sim::new();
    let point = |at: V2| vec![left(Pose::Point, TOWARD_CAMERA(), at)];
    show_palms(&mut sim, &point([0.3, 0.5]));
    sim.play(0.2, |_| point([0.3, 0.5]));
    sim.play(0.3, |k| point(lerp([0.3, 0.5], [0.5, 0.5], k)));
    let before = sim.g.mode();
    // A few frames read as something else: still held, nothing moves.
    let flicker = sim.play(0.15, |_| {
        vec![left(Pose::Fist, TOWARD_CAMERA(), [0.5, 0.5])]
    });
    assert_eq!((before, sim.g.mode()), ("pan", "pan"));
    assert_eq!(count(&flicker, "pan"), 0, "{flicker:?}");
    // Back to pointing: it carries on, no new palm needed.
    let on = sim.play(0.3, |k| point(lerp([0.5, 0.5], [0.6, 0.5], k)));
    assert!(count(&on, "pan") > 0, "{on:?}");
}

#[test]
fn a_fist_does_nothing() {
    let mut sim = Sim::new();
    let out = sim.play(0.8, |k| {
        vec![
            left(Pose::Fist, TOWARD_CAMERA(), lerp([0.3, 0.5], [0.1, 0.5], k)),
            right(Pose::Fist, TOWARD_CAMERA(), lerp([0.6, 0.5], [0.8, 0.5], k)),
        ]
    });
    assert!(out.is_empty(), "{out:?}");
    assert_eq!(sim.g.mode(), "");
}

#[test]
fn the_left_point_holds_the_workspace_and_drags_it_from_where_it_took_hold() {
    let fist = |at: V2| vec![left(Pose::Point, TOWARD_CAMERA(), at)];
    let mut sim = Sim::new();
    show_palms(&mut sim, &fist([0.3, 0.5]));
    let begin = sim.play(0.2, |_| fist([0.3, 0.5]));
    assert_eq!(sim.g.mode(), "pan");
    assert_eq!(count(&begin, "pan_begin"), 1);
    assert_eq!(count(&begin, "pan"), 0);
    // A small wobble while starting to point moves nothing.
    let size = features(&fist([0.3, 0.5])[0], 1.0, None).size;
    let wobble = sim.play(0.3, |k| fist([0.3 + 0.1 * size * (k * 6.0).sin(), 0.5]));
    assert_eq!(count(&wobble, "pan"), 0, "{wobble:?}");
    // Past the dead zone the workspace follows the fingertip, measured from the grab.
    let out = sim.play(0.5, |k| fist(lerp([0.3, 0.5], [0.5, 0.6], k)));
    let p = latest_xy(&out, "pan").unwrap();
    let moved = [0.2, 0.1];
    let k = (len2(moved) - PAN_DEADZONE * size) / len2(moved);
    assert!(len2(sub2(p, scale2(moved, k))) < 1e-3, "{p:?}");
    // Back where it took hold: back where the workspace was.
    let back = sim.play(0.5, |k| fist(lerp([0.5, 0.6], [0.3, 0.5], k)));
    assert!(len2(latest_xy(&back, "pan").unwrap()) < 1e-3, "{back:?}");
    assert!(sim.play(0.3, |_| fist([0.3, 0.5])).is_empty(), "no drift");
    // Opening the hand lets go.
    sim.play(0.2, |_| vec![left(Pose::Open, TOWARD_CAMERA(), [0.3, 0.5])]);
    assert_eq!(sim.g.mode(), "");
}

fn latest_xy(actions: &[Action], name: &str) -> Option<V2> {
    actions
        .iter()
        .rev()
        .find(|a| a.name() == name)
        .map(Action::xy)
}

/// Left point at `l`, right hand in `pose` at `r`.
fn holding(pose: impl Into<Shape>, l: V2, r: V2) -> Vec<Hand> {
    vec![
        left(Pose::Point, TOWARD_CAMERA(), l),
        right(pose, TOWARD_CAMERA(), r),
    ]
}

/// The fingertip-to-pinch distance in a two-hand scene.
fn gap(hands: &[Hand]) -> f32 {
    len2(sub2(grip(&hands[0]), grip(&hands[1])))
}

#[test]
fn a_right_pinch_zooms_the_held_workspace_without_panning_it() {
    let mut sim = Sim::new();
    show_palms(&mut sim, &holding(Pose::Open, [0.3, 0.5], [0.6, 0.5]));
    sim.play(0.2, |_| holding(Pose::Open, [0.3, 0.5], [0.6, 0.5]));
    assert_eq!(sim.g.mode(), "pan");
    let begin = sim.play(0.2, |_| holding(Pose::Pinch, [0.3, 0.5], [0.6, 0.5]));
    assert_eq!(sim.g.mode(), "zoom");
    assert_eq!(count(&begin, "zoom_begin"), 1);
    // Both hands move, the left one too: only the zoom changes.
    let scene = |k: f32| {
        holding(
            Pose::Pinch,
            lerp([0.3, 0.5], [0.2, 0.55], k),
            lerp([0.6, 0.5], [0.9, 0.5], k),
        )
    };
    let out = sim.play(0.5, scene);
    assert_eq!(count(&out, "pan"), 0, "{out:?}");
    let z = latest(&out, "zoom").unwrap();
    assert!(
        (z - (gap(&scene(1.0)) / gap(&scene(0.0))).ln()).abs() < 1e-3,
        "{z}"
    );
    assert!(z > 0.5);
    // Back to the start distance: back to the start zoom, exactly.
    let back = sim.play(0.5, |k| scene(1.0 - k));
    assert!(latest(&back, "zoom").unwrap().abs() < 1e-3, "{back:?}");
    // Letting go of the pinch keeps the zoom; panning again, from where the
    // fingertip is now.
    sim.play(0.5, scene);
    let release = sim.play(0.2, |_| holding(Pose::Open, [0.2, 0.55], [0.9, 0.5]));
    assert_eq!(
        count(&release, "zoom"),
        0,
        "the zoom stays where it was: {release:?}"
    );
    assert_eq!(sim.g.mode(), "pan");
    assert_eq!(count(&release, "pan_begin"), 1);
    assert_eq!(count(&release, "pan"), 0, "no jump: {release:?}");
}

#[test]
fn index_and_middle_swapping_mid_pinch_keeps_one_smooth_zoom() {
    // The hand model mixes those two fingers up; the zoom must not notice.
    let mut sim = Sim::new();
    show_palms(&mut sim, &holding(Pose::Open, [0.3, 0.5], [0.6, 0.5]));
    sim.play(0.2, |_| holding(Pose::Open, [0.3, 0.5], [0.6, 0.5]));
    sim.play(0.2, |_| holding(Shape::Pinch, [0.3, 0.5], [0.6, 0.5]));
    // Every other stretch the model labels the index as the middle finger.
    let out = sim.play(0.6, |k| {
        let mut hands = holding(Shape::Pinch, [0.3, 0.5], lerp([0.6, 0.5], [0.9, 0.5], k));
        if (k * 12.0) as u32 % 2 == 1 {
            for i in 5..9 {
                hands[1].points.swap(i, i + 4);
            }
            assert!(fingertips(&hands[1], 1.0).together(0, 2));
        }
        hands
    });
    assert_eq!(sim.g.mode(), "zoom");
    assert_eq!(count(&out, "zoom_begin"), 0, "{out:?}");
    let zooms: Vec<f32> = out
        .iter()
        .filter(|a| a.name() == "zoom")
        .map(|a| a.xy()[0])
        .collect();
    assert!(zooms.windows(2).all(|w| w[1] >= w[0] - 1e-3), "{zooms:?}");
    assert!(*zooms.last().unwrap() > 0.5, "{zooms:?}");
}

#[test]
fn left_three_fingers_against_the_right_point_step_the_text_size() {
    for held_by_left in [false] {
        let scene = |k: f32| {
            let (f, p) = (
                lerp([0.3, 0.5], [0.25, 0.5], k),
                lerp([0.55, 0.5], [0.9, 0.5], k),
            );
            if held_by_left {
                holding(Shape::Three, f, p)
            } else {
                vec![
                    left(Shape::Three, TOWARD_CAMERA(), [1.0 - p[0], p[1]]),
                    right(Pose::Point, TOWARD_CAMERA(), [1.0 - f[0], f[1]]),
                ]
            }
        };
        let d = |k: f32| {
            let h = scene(k);
            let (holder, pinch) = if held_by_left {
                (&h[0], &h[1])
            } else {
                (&h[1], &h[0])
            };
            len2(sub2(grip(holder), grip(pinch)))
        };
        let steps = ((d(1.0) / d(0.0)).ln() / FONT_STEP.ln() - FONT_SETTLE).ceil() as usize;
        assert!(steps >= 3, "{steps}");
        let mut sim = Sim::new();
        show_palms(&mut sim, &scene(0.0));
        sim.play(0.3, |_| scene(0.0));
        assert_eq!(sim.g.mode(), "font", "left point: {held_by_left}");
        let mut apart = sim.play(0.5, scene);
        apart.extend(sim.play(0.2, |_| scene(1.0)));
        let fonts: Vec<_> = apart
            .iter()
            .filter(|a| a.name() == "font")
            .cloned()
            .collect();
        assert_eq!(fonts, vec![Action::Font(1); steps], "{apart:?}");
        assert_eq!(
            count(&apart, "zoom") + count(&apart, "resize") + count(&apart, "pan"),
            0
        );
        let mut together = sim.play(0.5, |k| scene(1.0 - k));
        together.extend(sim.play(0.2, |_| scene(0.0)));
        let fonts: Vec<_> = together
            .iter()
            .filter(|a| a.name() == "font")
            .cloned()
            .collect();
        assert_eq!(fonts, vec![Action::Font(-1); steps], "{together:?}");
    }
}

#[test]
fn a_right_point_carries_the_pane_and_opening_drops_it() {
    let mut sim = Sim::new();
    let point = vec![right(Pose::Point, TOWARD_CAMERA(), [0.5, 0.5])];
    show_palms(&mut sim, &point);
    sim.play(0.2, |_| point.clone());
    assert_eq!(sim.g.mode(), "move");
    let moved = sim.play(0.5, |k| {
        vec![right(
            Pose::Point,
            TOWARD_CAMERA(),
            lerp([0.5, 0.5], [0.8, 0.7], k),
        )]
    });
    let d = sum(&moved, "move");
    assert!(
        (d[0] - 0.3).abs() < 0.02 && (d[1] - 0.2).abs() < 0.02,
        "{d:?}"
    );
    let dropped = sim.play(0.2, |_| {
        vec![right(Pose::Open, TOWARD_CAMERA(), [0.8, 0.7])]
    });
    assert_eq!(count(&dropped, "drop"), 1);
    assert_eq!(count(&dropped, "commit"), 0);
    assert_eq!(sim.g.mode(), "");
}

/// Right point at `r`, left hand in `pose` at `l`.
fn holding_pane(pose: impl Into<Shape>, l: V2, r: V2) -> Vec<Hand> {
    vec![
        left(pose, TOWARD_CAMERA(), l),
        right(Pose::Point, TOWARD_CAMERA(), r),
    ]
}

#[test]
fn opening_the_holding_palm_keeps_the_last_pane_size() {
    let mut sim = Sim::new();
    let scene = |x| holding_pane(Pose::Pinch, [x, 0.5], [0.7, 0.5]);
    show_palms(&mut sim, &scene(0.4));
    sim.play(0.3, |_| scene(0.4));
    assert!(latest(&sim.play(0.2, |_| scene(0.25)), "resize").is_some());
    let release = sim.play(0.25, |_| vec![
        left(Pose::Pinch, TOWARD_CAMERA(), [0.39, 0.5]),
        right(Pose::Open, TOWARD_CAMERA(), [0.6, 0.5]),
    ]);
    assert_eq!(count(&release, "resize") + count(&release, "move"), 0, "{release:?}");
    assert_eq!(count(&release, "drop"), 1, "{release:?}");
}

#[test]
fn a_left_pinch_resizes_the_held_pane_to_the_distance_and_back() {
    let scene = |x: f32| holding_pane(Pose::Pinch, [x, 0.5], [0.7, 0.5]);
    let d = |x: f32| {
        let h = scene(x);
        len2(sub2(grip(&h[1]), grip(&h[0])))
    };
    let mut sim = Sim::new();
    show_palms(&mut sim, &scene(0.4));
    let begin = sim.play(0.3, |_| scene(0.4));
    assert_eq!(sim.g.mode(), "resize");
    assert_eq!(count(&begin, "resize_begin"), 1);
    // One frame at a new distance: already the whole change, nothing trailing.
    let out = sim.play(1.0 / FPS, |_| scene(0.25));
    let r = latest(&out, "resize").unwrap();
    assert!((r - (d(0.25) / d(0.4)).ln()).abs() < 1e-4, "{r}");
    assert!(
        sim.play(0.3, |_| scene(0.25)).is_empty(),
        "no drift while the hands hold still"
    );
    let back = sim.play(0.4, |k| scene(0.25 + 0.15 * k));
    assert!(latest(&back, "resize").unwrap().abs() < 1e-3, "{back:?}");
    assert_eq!(count(&back, "move"), 0);
    sim.play(0.4, |k| scene(0.4 - 0.15 * k));
    // Letting go of the pinch keeps the size it had and the pane held, with
    // no jump…
    let held = sim.play(0.2, |_| scene(0.25));
    assert!(held.is_empty(), "{held:?}");
    let carry = sim.play(0.2, |_| holding_pane(Pose::Open, [0.25, 0.5], [0.7, 0.5]));
    assert_eq!(
        count(&carry, "resize") + count(&carry, "resize_begin"),
        0,
        "{carry:?}"
    );
    assert_eq!(sim.g.mode(), "move");
    assert_eq!(sum(&carry, "move"), [0.0, 0.0]);
    // …and the open right hand drops it.
    let out = sim.play(0.3, |_| {
        vec![
            left(Pose::Open, TOWARD_CAMERA(), [0.4, 0.5]),
            right(Pose::Open, TOWARD_CAMERA(), [0.7, 0.5]),
        ]
    });
    assert_eq!(count(&out, "drop"), 1);
}

/// The palm at `size` over time: pushes are quick growths.
fn push_scene(sizes: &'static [f32]) -> impl Fn(f32) -> Vec<Hand> {
    move |k| {
        let x = k * (sizes.len() - 1) as f32;
        let i = (x.floor() as usize).min(sizes.len() - 2);
        let s = sizes[i] + (sizes[i + 1] - sizes[i]) * (x - i as f32);
        vec![hand(
            Side::Right,
            Pose::Open,
            TOWARD_CAMERA(),
            [0.5, 0.5],
            s,
        )]
    }
}

#[test]
fn an_open_hand_by_itself_never_fits_a_pane() {
    let mut sim = Sim::new();
    sim.play(0.4, push_scene(&[1.0, 1.0]));
    let out = sim.play(1.2, push_scene(&[1.0, 1.0, 1.3, 1.05, 1.35, 1.0, 1.0]));
    assert_eq!(count(&out, "fit"), 0);
}

#[test]
fn thumb_index_toggles_fit_once_per_presentation_while_holding_canvas() {
    let scene = |shape| {
        vec![
            left(Pose::Point, TOWARD_CAMERA(), [0.3, 0.5]),
            right(shape, TOWARD_CAMERA(), [0.7, 0.5]),
        ]
    };
    let mut sim = Sim::new();
    show_palms(&mut sim, &scene(Shape::Point));
    sim.play(0.3, |_| scene(Shape::Point));
    for _ in 0..2 {
        assert_eq!(
            count(&sim.play(0.2, |_| scene(Shape::ThumbIndex)), "fit"),
            1
        );
        assert_eq!(
            count(&sim.play(1.0, |_| scene(Shape::ThumbIndex)), "fit"),
            0
        );
        assert_eq!(count(&sim.play(0.2, |_| scene(Shape::Point)), "fit"), 0);
    }
}

#[test]
fn left_hand_drift_cannot_interrupt_either_fit() {
    let scene = |pose, x| {
        vec![
            left(Pose::Point, TOWARD_CAMERA(), [x, 0.5]),
            right(pose, TOWARD_CAMERA(), [0.7, 0.5]),
        ]
    };
    let mut sim = Sim::new();
    show_palms(&mut sim, &scene(Shape::Point, 0.3));
    sim.play(0.3, |_| scene(Shape::Point, 0.3));
    for (pose, action) in [
        (Shape::ThumbIndex, Action::Fit),
        (Shape::Two, Action::FitAll),
    ] {
        let moving = sim.play(0.8, |k| scene(pose, 0.3 + 0.15 * k));
        let at = moving.iter().position(|a| *a == action).unwrap();
        assert_eq!(&moving[at..], &[action]);
    }
    let released = sim.play(0.3, |_| scene(Shape::Point, 0.45));
    assert_eq!(released, vec![Action::PanBegin]);
    assert!(
        count(
            &sim.play(0.3, |k| scene(Shape::Point, 0.45 + 0.15 * k)),
            "pan"
        ) > 0
    );
}

/// Right point holding the pane at [0.7, 0.5], left two fingers at height `y`.
fn scroll_scene(y: f32) -> Vec<Hand> {
    vec![
        left(Pose::Two, TOWARD_CAMERA(), [0.35, y]),
        right(Pose::Point, TOWARD_CAMERA(), [0.7, 0.5]),
    ]
}

#[test]
fn left_two_fingers_drag_the_held_terminal_text() {
    let mut sim = Sim::new();
    show_palms(&mut sim, &scroll_scene(0.4));
    sim.play(0.3, |_| scroll_scene(0.4));
    assert_eq!(sim.g.mode(), "scroll");
    // Down = the text follows the hand down: older output.
    let down = sim.play(0.5, |k| scroll_scene(0.4 + 0.2 * k));
    let s = sum(&down, "scroll")[0];
    assert!(s > 0.12 && s <= 0.2 + 1e-4, "{s}");
    assert_eq!(count(&down, "move"), 0, "the pane stays put: {down:?}");
    let still = sim.play(0.5, |_| scroll_scene(0.6));
    assert_eq!(count(&still, "scroll"), 0, "{still:?}");
    // Up: back toward the newest output.
    let up = sim.play(0.5, |k| scroll_scene(0.6 - 0.2 * k));
    assert!(sum(&up, "scroll")[0] < -0.12, "{up:?}");
}

#[test]
fn right_grab_then_left_index_middle_or_both_drags_the_content() {
    for shape in [Shape::Point, Shape::MiddlePoint, Shape::Two] {
        let mut sim = Sim::new();
        sim.g.set_monitor_group(true);
        let held = vec![right(Pose::Point, TOWARD_CAMERA(), [0.7, 0.5])];
        show_palms(&mut sim, &held);
        sim.play(0.3, |_| held.clone());
        let scene = |k: f32| holding_pane(shape, [0.3 + 0.2 * k, 0.4 + 0.2 * k], [0.7, 0.5]);
        sim.play(0.3, |_| scene(0.0));
        let out = sim.play(0.5, scene);
        let back = sim.play(0.5, |k| scene(1.0 - k));
        assert!(sum(&out, "scroll")[0] > 0.12, "{shape:?} {out:?}");
        assert!(sum(&back, "scroll")[0] < -0.12, "{shape:?} {back:?}");
        assert!(out.iter().all(|a| a.name() == "scroll"));
    }
}

#[test]
fn content_grab_survives_pose_changes_until_left_palm_or_loss() {
    let mut sim = Sim::new();
    let right_only = vec![right(Pose::Point, TOWARD_CAMERA(), [0.7, 0.5])];
    show_palms(&mut sim, &right_only);
    sim.play(0.3, |_| right_only.clone());
    let scene = |pose, k| holding_pane(pose, [0.3 + 0.15 * k, 0.4 + 0.15 * k], [0.7, 0.5]);
    for release_with_palm in [true, false] {
        sim.play(0.3, |_| scene(Shape::Point, 0.0));
        let out = sim.play(0.6, |k| scene(Shape::Pinch, k));
        assert!(sum(&out, "scroll")[0] > 0.1);
        assert!(out.iter().all(|a| a.name() == "scroll"));
        if release_with_palm {
            sim.play(0.3, |_| scene(Shape::Open, 1.0));
        } else {
            sim.play(1.0 / FPS, |_| right_only.clone());
        }
        assert_eq!(sim.g.mode(), "move");
        let idle = sim.play(0.3, |k| scene(Shape::Fist, 1.0 - k));
        assert_eq!(count(&idle, "scroll"), 0);
    }
}

#[test]
fn two_fingers_alone_scroll_nothing() {
    let mut sim = Sim::new();
    let two = |y: f32| vec![left(Pose::Two, TOWARD_CAMERA(), [0.35, y])];
    show_palms(&mut sim, &two(0.4));
    let out = sim.play(0.8, |k| two(0.4 + 0.2 * k));
    assert!(out.is_empty(), "{out:?}");
}

/// Left point at [0.3, 0.5], right three fingers at `x`.
fn session_scene(x: f32) -> Vec<Hand> {
    holding(Shape::Three, [0.3, 0.5], [x, 0.5])
}

#[test]
fn left_point_and_right_three_fingers_swipe_sessions() {
    let mut sim = Sim::new();
    show_palms(&mut sim, &session_scene(0.6));
    // Arriving and holding still: nothing yet, and no panning.
    let still = sim.play(0.4, |_| session_scene(0.6));
    assert_eq!(sim.g.mode(), "session");
    assert!(still.iter().all(|a| a.name() == "pan_begin"), "{still:?}");
    // A quick move apart: next session, once.
    let apart = sim.play(0.15, |k| session_scene(0.6 + 0.25 * k));
    assert_eq!(apart, vec![Action::Session(1)], "{apart:?}");
    // Bringing the hand straight back is not a swipe the other way.
    let back = sim.play(0.2, |k| session_scene(0.85 - 0.25 * k));
    assert!(back.is_empty(), "{back:?}");
    sim.play(0.8, |_| session_scene(0.6));
    // A quick move together: previous session.
    let together = sim.play(0.15, |k| session_scene(0.6 - 0.2 * k));
    assert_eq!(together, vec![Action::Session(-1)], "{together:?}");
    sim.play(0.8, |_| session_scene(0.4));
    // Drifting slowly does nothing.
    let drift = sim.play(2.0, |k| session_scene(0.4 + 0.3 * k));
    assert!(drift.is_empty(), "{drift:?}");
    // Three fingers arriving at speed do nothing until they slow down.
    let mut sim = Sim::new();
    show_palms(&mut sim, &holding(Pose::Open, [0.3, 0.5], [0.6, 0.5]));
    sim.play(0.2, |_| holding(Pose::Open, [0.3, 0.5], [0.6, 0.5]));
    let arrive = sim.play(0.15, |k| session_scene(0.6 + 0.25 * k));
    assert_eq!(count(&arrive, "session"), 0, "{arrive:?}");
}

#[test]
fn three_fingers_misread_for_a_moment_keep_their_text_size_steps() {
    // As logged: the shape drops out for a few frames mid-gesture. The
    // steps must carry on from where the gesture began, not start over.
    let scene = |x: f32, misread: bool| {
        let shape = if misread { Shape::Fist } else { Shape::Three };
        vec![
            left(shape, TOWARD_CAMERA(), [x, 0.5]),
            right(Pose::Point, TOWARD_CAMERA(), [0.75, 0.5]),
        ]
    };
    let run = |flicker: bool| {
        let mut sim = Sim::new();
        show_palms(&mut sim, &scene(0.5, false));
        sim.play(0.3, |_| scene(0.5, false));
        assert_eq!(sim.g.mode(), "font");
        let mut out = Vec::new();
        let frames = (0.8 * FPS) as usize;
        for i in 0..frames {
            let x = 0.5 - 0.35 * (i + 1) as f32 / frames as f32;
            out.extend(sim.play(1.0 / FPS, |_| scene(x, flicker && i % 10 >= 6)));
        }
        out.extend(sim.play(0.2, |_| scene(0.15, false)));
        out.iter()
            .filter(|a| a.name() == "font")
            .cloned()
            .collect::<Vec<_>>()
    };
    let steady = run(false);
    assert!(steady.len() >= 3, "{steady:?}");
    assert_eq!(run(true), steady);
}

/// Left point at `l`, right open palm at [0.6, 0.5] and `size` (bigger =
/// nearer the screen).
fn palm_scene(l: V2, size: f32) -> Vec<Hand> {
    vec![
        left(Pose::Point, TOWARD_CAMERA(), l),
        hand(Side::Right, Pose::Open, TOWARD_CAMERA(), [0.6, 0.5], size),
    ]
}

#[test]
fn right_v_sign_toggles_fit_all_once_per_presentation() {
    let mut sim = Sim::new();
    show_palms(&mut sim, &palm_scene([0.3, 0.5], 1.0));
    sim.play(0.4, |_| palm_scene([0.3, 0.5], 1.0));
    let push = sim.play(0.25, |k| palm_scene([0.3, 0.5], 1.0 + 0.5 * k));
    assert_eq!(count(&push, "fit_all"), 0);
    let scene = |pose| {
        vec![
            left(Pose::Point, TOWARD_CAMERA(), [0.3, 0.5]),
            right(pose, TOWARD_CAMERA(), [0.7, 0.5]),
        ]
    };
    for _ in 0..2 {
        assert_eq!(sim.play(0.2, |_| scene(Shape::Two)), vec![Action::FitAll]);
        assert!(sim.play(0.6, |_| scene(Shape::Two)).is_empty());
        assert_eq!(
            sim.play(0.2, |_| scene(Shape::ThumbIndex)),
            vec![Action::Fit]
        );
    }
}

#[test]
fn a_slow_palm_or_a_moving_hold_does_not_fit_everything() {
    let start = |sim: &mut Sim| {
        show_palms(sim, &palm_scene([0.3, 0.5], 1.0));
        sim.play(0.4, |_| palm_scene([0.3, 0.5], 1.0));
    };
    // The palm drifting nearer slowly.
    let mut sim = Sim::new();
    start(&mut sim);
    let slow = sim.play(3.0, |k| palm_scene([0.3, 0.5], 1.0 + 0.5 * k));
    assert_eq!(count(&slow, "fit_all"), 0, "{slow:?}");
    // The holding hand dragging the workspace while the palm comes nearer.
    let mut sim = Sim::new();
    start(&mut sim);
    let moving = sim.play(0.25, |k| {
        palm_scene(lerp([0.3, 0.5], [0.1, 0.6], k), 1.0 + 0.5 * k)
    });
    assert_eq!(count(&moving, "fit_all"), 0, "{moving:?}");
    // A palm moving on its own cannot fit the workspace.
    let mut sim = Sim::new();
    sim.play(0.4, |_| {
        vec![hand(
            Side::Right,
            Pose::Open,
            TOWARD_CAMERA(),
            [0.6, 0.5],
            1.0,
        )]
    });
    let alone = sim.play(0.25, |k| {
        vec![hand(
            Side::Right,
            Pose::Open,
            TOWARD_CAMERA(),
            [0.6, 0.5],
            1.0 + 0.5 * k,
        )]
    });
    assert_eq!(count(&alone, "fit_all"), 0, "{alone:?}");
}

#[test]
fn the_right_point_never_switches_sessions() {
    // Three fingers against the held pane are text size, not sessions.
    let mut sim = Sim::new();
    let scene = |x: f32| {
        vec![
            left(Shape::Three, TOWARD_CAMERA(), [x, 0.5]),
            right(Pose::Point, TOWARD_CAMERA(), [0.7, 0.5]),
        ]
    };
    show_palms(&mut sim, &scene(0.4));
    sim.play(0.4, |_| scene(0.4));
    assert_eq!(sim.g.mode(), "font");
    let out = sim.play(0.15, |k| scene(0.4 - 0.2 * k));
    assert_eq!(count(&out, "session"), 0, "{out:?}");
}

#[test]
fn losing_the_hand_never_drops_the_pane() {
    let mut sim = Sim::new();
    let point = vec![right(Pose::Point, TOWARD_CAMERA(), [0.5, 0.5])];
    show_palms(&mut sim, &point);
    sim.play(0.2, |_| point.clone());
    // The camera loses the hand for a second: still carried.
    let gap = sim.play(1.0, |_| vec![]);
    assert!(gap.is_empty(), "{gap:?}");
    assert_eq!(sim.g.mode(), "move");
    // It comes back pointing somewhere else: no jump, then it carries on.
    let back = sim.play(0.4, |k| {
        vec![right(
            Pose::Point,
            TOWARD_CAMERA(),
            lerp([0.7, 0.5], [0.8, 0.5], k),
        )]
    });
    let d = sum(&back, "move");
    // (The point takes a moment to register again, so a little of the motion is not carried.)
    assert!(d[0] > 0.05 && d[0] <= 0.1 + 1e-4, "{d:?}");
    // Between poses: still held.
    let unclear = sim.play(0.5, |_| {
        vec![right(Pose::Fist, TOWARD_CAMERA(), [0.8, 0.5])]
    });
    assert_eq!(
        count(&unclear, "drop") + count(&unclear, "commit"),
        0,
        "{unclear:?}"
    );
    // Gone for good: put down where it is, never dropped in the bin.
    let lost = sim.play(2.5, |_| vec![]);
    assert_eq!(count(&lost, "commit"), 1, "{lost:?}");
    assert_eq!(count(&lost, "drop"), 0);
    assert_eq!(sim.g.mode(), "");
}

#[test]
fn held_v_reports_absolute_camera_positions_until_open_palm() {
    let mut sim = Sim::new();
    sim.g.set_monitor_group(true);
    let pose = |shape, x, y| vec![left(shape, TOWARD_CAMERA(), [x, y])];
    assert!(sim.play(0.3, |_| pose(Pose::Two, 0.25, 0.4)).is_empty());
    show_palms(&mut sim, &pose(Pose::Two, 0.25, 0.4));
    for (x, y) in [(0.25, 0.4), (0.75, 0.4), (0.75, 0.64), (0.25, 0.4)] {
        let hands = pose(Pose::Two, x, y);
        if y > 0.5 {
            // Both extended tips are still in the upper-right cell.
            assert!([8, 12].iter().all(|&i| hands[0].points[i][1] < 0.5));
        }
        for _ in 0..12 {
            sim.frame += 1;
            sim.g.update(&hands, 16.0 / 9.0, sim.now());
        }
        sim.frame += 1;
        let actions = sim.g.update(&hands, 16.0 / 9.0, sim.now());
        let [Action::Monitor(point)] = actions.as_slice() else {
            panic!("{actions:?}")
        };
        assert_eq!([point[0] >= 0.5, point[1] >= 0.5], [x >= 0.5, y >= 0.5]);
    }
    assert!(sim.play(0.3, |_| pose(Pose::Open, 0.5, 0.4)).is_empty());
    assert_eq!(sim.g.mode(), "");
}

fn clustered_left_v(at: V2) -> Hand {
    let mut h = left(Pose::Two, TOWARD_CAMERA(), at);
    // A turned hand: the three tucked tips project together beyond their knuckles.
    let knuckle = h.points[17];
    for (tip, offset) in [(4, 0.0), (16, 0.015), (20, -0.015)] {
        h.points[tip] = [knuckle[0] - 0.055 + offset, knuckle[1] - 0.095, 0.0];
    }
    h
}

#[test]
fn clustered_v_scrolls_the_held_pane_with_or_without_monitor_group() {
    for monitor_group in [false, true] {
        let mut sim = Sim::new();
        sim.g.set_monitor_group(monitor_group);
        let pointing = right(Pose::Point, TOWARD_CAMERA(), [0.7, 0.5]);
        show_palms(&mut sim, std::slice::from_ref(&pointing));
        sim.play(0.3, |_| vec![pointing.clone()]);
        let scene = |y| vec![pointing.clone(), clustered_left_v([0.35, y])];
        sim.play(0.3, |_| scene(0.4));
        assert_eq!(sim.g.mode(), "scroll");
        let down = sim.play(0.5, |k| scene(0.4 + 0.2 * k));
        assert!(sum(&down, "scroll")[0] > 0.12);
        assert_eq!(count(&down, "monitor"), 0);
    }
}

#[test]
fn held_monitor_v_accepts_clustered_tips_and_pauses_when_they_separate() {
    let mut sim = Sim::new();
    sim.g.set_monitor_group(true);
    let h = clustered_left_v([0.82, 0.5]);
    show_palms(&mut sim, std::slice::from_ref(&h));
    let held = sim.play(0.3, |_| vec![h.clone()]);
    assert!(held.iter().any(|a| matches!(a, Action::Monitor(p) if p[0] > 2.0 / 3.0)));
    let mut apart = h.clone();
    apart.points[20][0] -= 0.15;
    assert!(sim.play(0.2, |_| vec![apart.clone()]).is_empty());
    assert!(count(&sim.play(0.3, |_| vec![h.clone()]), "monitor") > 0);
    assert!(sim.play(0.3, |_| vec![left(Pose::Open, TOWARD_CAMERA(), [0.82, 0.5])]).is_empty());
    assert_eq!(sim.g.mode(), "");
}
