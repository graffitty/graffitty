//! Hand poses → workspace actions.
//!
//! Poses come only from the five fingertips ([`crate::fingertips`]): which
//! tips touch, and whether each finger is folded, bent or straight.
//! Distances are in camera frame heights ("fh"), times in seconds. Hands are
//! in the mirrored frame, so "left" on screen is the user's left.
//!
//! A pointing hand holds something, at its fingertip; a pinch with the other
//! hand works on it. Every distance is measured against the moment its
//! gesture began, so the same hands in the same place always give the same
//! result.
//!
//! Every hold starts with that hand's open palm, then the pose within
//! [`GRAB_AFTER_PALM`]; a hand that comes into view already pointing grabs
//! nothing. Only an open palm (or losing the hand) lets go.
//!
//! | Gesture | Action |
//! | --- | --- |
//! | Left palm, then point, move | [`Action::Pan`] the workspace |
//! | Left point + right pinch, apart/together | [`Action::Zoom`] the workspace |
//! | Left point + right three fingers (thumb on pinky), quickly apart/together | [`Action::Session`] next/previous |
//! | Left point + right index and middle fingers extended | [`Action::FitAll`] |
//! | Right palm, then point, move | [`Action::Move`] the pane; open palm = [`Action::Drop`] |
//! | Right point + left pinch, apart/together | [`Action::Resize`] the pane |
//! | Right point + left three fingers, apart/together | [`Action::Font`] bigger/smaller |
//! | Left point holding canvas + right thumb and index extended | [`Action::Fit`] |
//! | Right point + left index, middle or both, move down/up | [`Action::Scroll`] up/down: the text follows the hand |

use crate::fingertips::{Bend, TOUCH, Tips, fingertips, hand_size};
use crate::{Hand, Side};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pose {
    /// All four fingers straight; the thumb touches no tip.
    Open,
    /// All four fingers folded. Does nothing: a fist's position wobbles.
    Fist,
    /// One finger straight, the rest folded. The model mixes up the index
    /// and middle fingers, so either one may be the straight one.
    Point,
    /// Thumb and index extended while the other hand holds the canvas.
    ThumbIndex,
    /// Index and middle straight, ring and pinky folded: ✌️.
    Two,
    /// Thumb against the index or the middle tip: the hand model often
    /// mixes those two fingers up, so either one is the same pinch.
    Pinch,
    /// Three fingers up: the thumb against the pinky tip, the index,
    /// middle and ring tips away from them.
    Three,
    Other,
}

impl Pose {
    pub fn name(self) -> &'static str {
        match self {
            Pose::Open => "open",
            Pose::Fist => "fist",
            Pose::Point => "point",
            Pose::ThumbIndex => "thumb_index",
            Pose::Two => "two",
            Pose::Pinch => "pinch",
            Pose::Three => "three",
            Pose::Other => "other",
        }
    }

    /// Read a hand's pose from its fingertips alone. `was`: the pose in the
    /// previous frame; a pinch holds until its tips part a little further
    /// than they had to close, so it does not flicker at the edge.
    pub fn of(tips: &Tips, was: Option<Pose>) -> Pose {
        let folded = |f: usize| tips.bend(f) == Bend::Folded;
        let straight = |f: usize| tips.bend(f) == Bend::Straight;
        // Only the two pinching tips count: a hand turned sideways or away
        // from the camera bunches the other tips against them in the image.
        // The back of a fist, thumb lying over the folded fingers, is no
        // pinch: the pinching finger must reach out past its knuckle, or two
        // of the other fingers stand straight. A middle finger bends to meet
        // the thumb (reach 0.6-1.0 in recordings) while the rest stay up.
        let gap = |f: usize| {
            let (a, b) = (tips.points[0], tips.points[f]);
            (a[0] - b[0]).hypot(a[1] - b[1]) / tips.size
        };
        let pinched = |f: usize, pose: Pose| {
            let limit = if was == Some(pose) {
                PINCH_RELEASE
            } else {
                TOUCH
            };
            let others_up = (1..5).filter(|&o| o != f && straight(o)).count() >= 2;
            gap(f) < limit && (tips.reach[f] > 1.0 || others_up)
        };
        let pinch = pinched(1, Pose::Pinch) || pinched(2, Pose::Pinch);
        // In a ✌️ the thumb holds the folded ring and pinky down: three
        // fingers keep the ring finger up, and no other tip at the thumb.
        let pinky = pinched(4, Pose::Three) && !folded(3) && !(1..4).any(|f| tips.together(0, f));
        if pinch && (!pinky || gap(1).min(gap(2)) <= gap(4)) {
            Pose::Pinch
        } else if pinky {
            Pose::Three
        } else if (1..5).all(folded) {
            Pose::Fist
        } else if (straight(1) && folded(2) || straight(2) && folded(1)) && folded(3) && folded(4) {
            Pose::Point
        } else if straight(1) && straight(2) && folded(3) && folded(4) {
            Pose::Two
        } else if (1..5).all(straight) && tips.groups[0] == 0 {
            Pose::Open
        } else {
            Pose::Other
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// The left fist took hold of the workspace: remember the view now.
    PanBegin,
    /// How far the held workspace has moved since [`Action::PanBegin`], fh.
    Pan([f32; 2]),
    /// Grabbed pane displacement since the last [`Action::Move`], fh.
    Move([f32; 2]),
    /// A carried pane was let go without a drop: put it down, never close it.
    Commit,
    /// The open palm let go of a carried pane: over the bin, this closes it.
    Drop,
    /// A workspace zoom started: remember the zoom now.
    ZoomBegin,
    /// Workspace zoom against its value at [`Action::ZoomBegin`], ln(scale):
    /// how far apart the hands are now against how far they were then.
    Zoom(f32),
    /// A pane resize started: remember the pane's size now.
    ResizeBegin,
    /// Selected pane size against [`Action::ResizeBegin`], ln(scale).
    Resize(f32),
    Fit,
    /// Fit every pane of the tab in view; again = back to the view before.
    FitAll,
    Session(i8),
    /// Centre of all five fingers in normalized mirrored camera coordinates.
    Monitor([f32; 2]),
    /// Scroll distance in fh, positive toward older output.
    Scroll(f32),
    Font(i8),
}

impl Action {
    pub fn name(&self) -> &'static str {
        match self {
            Action::PanBegin => "pan_begin",
            Action::Pan(_) => "pan",
            Action::Move(_) => "move",
            Action::Commit => "commit",
            Action::Drop => "drop",
            Action::ZoomBegin => "zoom_begin",
            Action::Zoom(_) => "zoom",
            Action::ResizeBegin => "resize_begin",
            Action::Resize(_) => "resize",
            Action::Fit => "fit",
            Action::FitAll => "fit_all",
            Action::Session(_) => "session",
            Action::Monitor(_) => "monitor",
            Action::Scroll(_) => "scroll",
            Action::Font(_) => "font",
        }
    }

    pub fn xy(&self) -> [f32; 2] {
        match *self {
            Action::Pan(v) | Action::Move(v) | Action::Monitor(v) => v,
            Action::Zoom(x) | Action::Resize(x) | Action::Scroll(x) => [x, 0.0],
            Action::Session(x) | Action::Font(x) => [x as f32, 0.0],
            Action::PanBegin
            | Action::Commit
            | Action::Drop
            | Action::Fit
            | Action::FitAll
            | Action::ZoomBegin
            | Action::ResizeBegin => [0.0, 0.0],
        }
    }
}

/// A missing hand keeps its gesture this long (the model drops frames).
const GRACE: f64 = 0.25;
/// A pose counts once held this long.
const POSE_HOLD: f64 = 0.08;
/// A pinch already held lasts until its tips are this many hand sizes apart.
const PINCH_RELEASE: f32 = 0.4;
/// The held workspace stays still until the fingertip moves this many hand
/// sizes, so pointing or starting a pinch does not nudge it.
const PAN_DEADZONE: f32 = 0.15;
/// Smallest pan change worth sending, fh.
const PAN_SEND: f32 = 0.001;
/// A carried pane whose pointing hand has not been seen this long is put
/// down (not dropped).
const PUT_DOWN_AFTER: f64 = 2.0;
/// A hold (a point) starts only this soon after that hand showed an
/// open palm, so a hand that merely comes into view grabs nothing.
const GRAB_AFTER_PALM: f64 = 0.8;
/// A pinch or three fingers misread for up to this long keeps its tool, and
/// the tool keeps measuring from where it began.
const TOOL_GRACE: f64 = 0.35;
/// Smallest scroll worth sending, fh.
const SCROLL_STEP: f32 = 0.004;
/// Two fingers slower than this (fh per second) are holding still: their
/// jitter scrolls nothing.
const SCROLL_MOVING: f32 = 0.08;
/// Hands this much further apart (or closer) = one text size step.
const FONT_STEP: f32 = 1.15;
/// A text size step needs the distance this far (in steps) past it.
const FONT_SETTLE: f32 = 0.6;
/// Smallest zoom or resize change worth sending, ln(scale).
const SPAN_SEND: f32 = 0.002;
/// The hands moving apart (or together) this fast, ln(distance) per second,
/// switch session once…
const SESSION_RATE: f32 = 1.5;
/// …and again only after slowing below this.
const SESSION_REARM: f32 = 0.4;
/// Bringing the hand back after a swipe is not a swipe the other way.
const SESSION_RETURN: f64 = 0.6;

type V2 = [f32; 2];

fn sub2(a: V2, b: V2) -> V2 {
    [a[0] - b[0], a[1] - b[1]]
}
fn len2(a: V2) -> f32 {
    a[0].hypot(a[1])
}
fn scale2(a: V2, s: f32) -> V2 {
    [a[0] * s, a[1] * s]
}

/// A turned hand can project the tucked tips past the knuckles. Their cluster
/// still distinguishes the V from a spread palm.
fn clustered_v(tips: &Tips) -> bool {
    tips.bend(1) == Bend::Straight && tips.bend(2) == Bend::Straight
        && [(0, 3), (0, 4), (3, 4)].iter().all(|&(a, b)| {
            len2(sub2(tips.points[a], tips.points[b])) <= 0.4 * tips.size
        })
}

/// What one hand shows in one frame.
#[derive(Clone, Copy, Debug)]
struct Features {
    pose: Pose,
    tips: Tips,
    /// Where the hand acts: a pinch's thumb tip, a point's fingertip, a
    /// ✌️'s two tips; the palm centre for other poses.
    grip: V2,
    palm: V2,
    monitor_point: V2,
    /// Apparent hand size, which grows as the hand nears the camera.
    size: f32,
}

fn features(hand: &Hand, aspect: f32, was: Option<Pose>) -> Features {
    let tips = fingertips(hand, aspect);
    let pose = Pose::of(&tips, was);
    let image = |i: usize| [hand.points[i][0] * aspect, hand.points[i][1]];
    let center = [0, 5, 9, 13, 17].iter().fold([0.0, 0.0], |acc, &i| {
        [acc[0] + image(i)[0] / 5.0, acc[1] + image(i)[1] / 5.0]
    });
    let grip = match pose {
        // The thumb tip: the same point whichever finger meets it.
        Pose::Pinch | Pose::Three => tips.points[0],
        // The straight one, whichever finger the model calls it.
        Pose::Point if tips.bend(1) == Bend::Straight => tips.points[1],
        Pose::Point => tips.points[2],
        Pose::Two => scale2(
            [
                tips.points[1][0] + tips.points[2][0],
                tips.points[1][1] + tips.points[2][1],
            ],
            0.5,
        ),
        _ => center,
    };
    Features {
        pose,
        tips,
        grip,
        palm: center,
        // Give each finger one vote, including the curled ones: thumb IP and the four PIP joints.
        monitor_point: [0, 1].map(|axis| {
            [3, 6, 10, 14, 18].iter().map(|&i| hand.points[i][axis]).sum::<f32>() / 5.0
        }),
        size: hand_size(hand, aspect),
    }
}

/// One hand as the rules see it in the newest frame ([`Gestures::probe`]).
#[derive(Clone, Copy, Debug)]
pub struct Probe {
    /// This frame's pose, before it has been held long enough to count.
    pub raw: Pose,
    pub pose: Option<Pose>,
    /// Apparent hand size, frame heights.
    pub size: f32,
    /// How fast the size grows, ln(size) per second; positive = nearer.
    pub size_rate: f32,
    pub reach: [f32; 5],
    pub groups: [u8; 5],
}

/// The distance between two hands, against the distance when the gesture began.
#[derive(Clone, Copy)]
struct Span {
    start: f32,
    now: f32,
    sent: f32,
}

impl Span {
    fn new(d: f32) -> Self {
        let d = d.max(1e-3);
        Span {
            start: d,
            now: d,
            sent: 0.0,
        }
    }

    /// ln(now / start): the same hands at the same distance give the same value.
    fn scale(&self) -> f32 {
        (self.now / self.start).ln()
    }

    /// Takes this frame's distance as it is (no smoothing, so no lag and no
    /// drift); returns the scale when it has moved enough to send.
    fn update(&mut self, d: f32) -> Option<f32> {
        self.now = d.max(1e-3);
        let scale = self.scale();
        ((scale - self.sent).abs() > SPAN_SEND).then(|| {
            self.sent = scale;
            scale
        })
    }
}

/// What the other hand's pinch does to whatever the pointing hand holds.
enum Tool {
    /// Index or middle pinch: zoom the workspace / resize the pane.
    Scale(Span),
    /// Three fingers on the pane: text size, in whole steps.
    Font { span: Span, steps: i32 },
    /// Three fingers on the workspace: a quick swipe apart = next session,
    /// together = previous.
    Session(Swipe),
    /// Drag terminal text vertically with the active fingertip(s).
    Scroll(Pose, Drag),
}

/// Filter small motions along one axis.
struct Drag {
    /// Position along the axis in the last frame, and when; NaN after a gap.
    last: f32,
    at: f64,
    /// Smoothed speed, fh per second.
    speed: f32,
    /// Scroll not yet sent, fh.
    carry: f32,
}

impl Drag {
    fn new(t: f64) -> Drag {
        Drag {
            last: f32::NAN,
            at: t,
            speed: 0.0,
            carry: 0.0,
        }
    }

    fn update(&mut self, y: f32, t: f64) -> f32 {
        let dt = (t - self.at).clamp(1e-3, 0.2);
        self.at = t;
        if self.last.is_nan() {
            self.last = y;
            return 0.0;
        }
        let dy = y - self.last;
        self.last = y;
        let a = 1.0 - (-dt as f32 / 0.06).exp();
        self.speed += a * (dy / dt as f32 - self.speed);
        if self.speed.abs() > SCROLL_MOVING {
            self.carry += dy;
        }
        if self.carry.abs() >= SCROLL_STEP {
            std::mem::take(&mut self.carry)
        } else {
            0.0
        }
    }
}

/// How fast the distance between the hands changes.
struct Swipe {
    /// ln(distance) and when, in the last update.
    last: f32,
    at: f64,
    /// ln(distance) per second, smoothed.
    rate: f32,
    /// Slowed down since the last swipe; starts disarmed, so a hand that
    /// arrives moving fast does nothing.
    armed: bool,
    /// The last switch and its direction.
    fired: Option<(f64, i8)>,
}

impl Swipe {
    fn update(&mut self, d: f32, t: f64, out: &mut Vec<Action>) {
        let ln = d.max(1e-3).ln();
        let dt = (t - self.at).clamp(1e-3, 0.2);
        let a = 1.0 - (-dt as f32 / 0.06).exp();
        self.rate += a * ((ln - self.last) / dt as f32 - self.rate);
        self.last = ln;
        self.at = t;
        if self.rate.abs() < SESSION_REARM {
            self.armed = true;
        }
        let dir = if self.rate > SESSION_RATE {
            1
        } else if self.rate < -SESSION_RATE {
            -1
        } else {
            return;
        };
        if !self.armed {
            return;
        }
        self.armed = false;
        let returning = self
            .fired
            .is_some_and(|(when, was)| was == -dir && t - when < SESSION_RETURN);
        if !returning {
            out.push(Action::Session(dir));
            self.fired = Some((t, dir));
        }
    }
}

impl Tool {
    /// `canvas`: the workspace is held (else the pane).
    fn for_pose(pose: Option<Pose>, d: f32, t: f64, canvas: bool) -> Option<Tool> {
        match pose? {
            pose @ (Pose::Point | Pose::Two) if !canvas => Some(Tool::Scroll(pose, Drag::new(t))),
            Pose::Pinch => Some(Tool::Scale(Span::new(d))),
            Pose::Three if canvas => Some(Tool::Session(Swipe {
                last: d.max(1e-3).ln(),
                at: t,
                rate: 0.0,
                armed: false,
                fired: None,
            })),
            Pose::Three => Some(Tool::Font {
                span: Span::new(d),
                steps: 0,
            }),
            _ => None,
        }
    }

    fn pose(&self) -> Pose {
        match self {
            Tool::Scale(_) => Pose::Pinch,
            Tool::Font { .. } | Tool::Session(_) => Pose::Three,
            Tool::Scroll(pose, _) => *pose,
        }
    }

    /// `d`: holder-to-tool distance; `at`: where the tool hand acts.
    /// `scaled` wraps a scale for this holder (zoom or resize).
    fn update(&mut self, d: f32, at: V2, t: f64, scaled: fn(f32) -> Action, out: &mut Vec<Action>) {
        match self {
            Tool::Session(swipe) => swipe.update(d, t, out),
            Tool::Scroll(_, drag) => {
                let distance = drag.update(at[1], t);
                if distance != 0.0 { out.push(Action::Scroll(distance)); }
            }
            Tool::Scale(span) => {
                if let Some(scale) = span.update(d) {
                    out.push(scaled(scale));
                }
            }
            Tool::Font { span, steps } => {
                // Like a pinch zoom, in steps of the distance at the start:
                // apart = bigger, together = smaller, back = where it began.
                span.update(d);
                let target = span.scale() / FONT_STEP.ln();
                // Change only well past a step, so a hand on the edge does not flicker.
                while target - *steps as f32 > FONT_SETTLE {
                    out.push(Action::Font(1));
                    *steps += 1;
                }
                while (*steps as f32) - target > FONT_SETTLE {
                    out.push(Action::Font(-1));
                    *steps -= 1;
                }
            }
        }
    }
}

/// Keeps a holder's tool in step with the other hand: starts it when a pinch
/// appears, ends it when the pinch goes. Returns whether a tool just ended.
fn sync_tool(
    tool: &mut Option<Tool>,
    hand: &Track,
    d: f32,
    t: f64,
    begin: Action,
    out: &mut Vec<Action>,
) -> bool {
    let other = hand.posed();
    let current = tool.as_ref().map(Tool::pose);
    if current == other {
        return false;
    }
    // A brief misread is not letting go: only an open hand, the other
    // tool's pose or a longer gap ends it.
    if let Some(pose) = current {
        let switching = matches!(
            other,
            Some(Pose::Open | Pose::Pinch | Pose::Three | Pose::Two)
        );
        let switching = switching || (begin == Action::ResizeBegin && other == Some(Pose::Point));
        if !switching && hand.present && t - hand.last_seen(pose) < TOOL_GRACE {
            return false;
        }
    }
    let ended = tool.take().is_some();
    *tool = Tool::for_pose(other, d, t, begin == Action::ZoomBegin);
    if matches!(tool, Some(Tool::Scale(_))) {
        out.push(begin);
    }
    ended
}

#[derive(Default)]
struct Track {
    seen: f64,
    present: bool,
    f: Option<Features>,
    raw: Option<Pose>,
    pose: Option<Pose>,
    since: f64,
    last: f64,
    velocity: V2,
    size_rate: f32,
    /// The fingertip in the newest frame that read as a point. A held point
    /// acts from here, so the in-between shapes of opening the hand (whose
    /// position falls back to the palm) move nothing.
    tip: Option<V2>,
    /// When [`Track::tip`] was last seen.
    tip_at: f64,
    /// When the settled pose was last an open palm.
    palm_shown: Option<f64>,
    /// When this frame's pose was last a pinch, and three fingers.
    pinch_at: f64,
    three_at: f64,
    two_at: f64,
}

impl Track {
    fn update(&mut self, hand: Option<&Hand>, aspect: f32, t: f64, canvas_tool: bool, allow_clustered_v: bool) {
        let Some(hand) = hand else {
            self.present = self.f.is_some() && t - self.seen < GRACE;
            if !self.present {
                *self = Track {
                    palm_shown: self.palm_shown,
                    ..Track::default()
                };
            }
            return;
        };
        let mut f = features(hand, aspect, self.raw);
        if allow_clustered_v && matches!(f.pose, Pose::Other | Pose::Open) && clustered_v(&f.tips) {
            f.pose = Pose::Two;
        }
        if canvas_tool
            && f.pose == Pose::Point
            && f.tips.bend(1) == Bend::Straight
            && f.tips.bend(0) == Bend::Straight
            && f.tips.groups[0] == 0
        {
            f.pose = Pose::ThumbIndex;
        }
        let dt = (t - self.last).clamp(1e-3, 0.2) as f32;
        match self.f {
            Some(prev) if t - self.seen < GRACE => {
                let a = 1.0 - (-dt / 0.06).exp();
                let v = scale2(sub2(f.grip, prev.grip), 1.0 / dt);
                self.velocity = [
                    self.velocity[0] + a * (v[0] - self.velocity[0]),
                    self.velocity[1] + a * (v[1] - self.velocity[1]),
                ];
                let r = (f.size / prev.size.max(1e-4)).ln() / dt;
                let b = 1.0 - (-dt / 0.08).exp();
                self.size_rate += b * (r - self.size_rate);
            }
            _ => {
                self.velocity = [0.0, 0.0];
                self.size_rate = 0.0;
            }
        }
        match f.pose {
            Pose::Point => {
                self.tip = Some(f.grip);
                self.tip_at = t;
            }
            Pose::Pinch => self.pinch_at = t,
            Pose::Three => self.three_at = t,
            Pose::Two => self.two_at = t,
            _ => {}
        }
        if self.raw != Some(f.pose) {
            self.raw = Some(f.pose);
            self.since = t;
        }
        if t - self.since >= POSE_HOLD {
            self.pose = Some(f.pose);
        }
        if self.pose == Some(Pose::Open) {
            self.palm_shown = Some(t);
        }
        self.f = Some(f);
        self.seen = t;
        self.last = t;
        self.present = true;
    }

    /// Seen in this very frame, not held over a detection gap.
    fn fresh(&self, t: f64) -> bool {
        self.present && self.seen == t
    }

    fn is(&self, pose: Pose) -> bool {
        self.posed() == Some(pose)
    }

    fn posed(&self) -> Option<Pose> {
        self.pose.filter(|_| self.present)
    }

    fn feat(&self) -> Option<Features> {
        self.f.filter(|_| self.present)
    }

    /// When this hand last read as `pose` in a frame (pinch or three fingers).
    fn last_seen(&self, pose: Pose) -> f64 {
        match pose {
            Pose::Point => self.tip_at,
            Pose::Pinch => self.pinch_at,
            Pose::Three => self.three_at,
            Pose::Two => self.two_at,
            _ => f64::NEG_INFINITY,
        }
    }

    /// Showed an open palm just before this pose: a deliberate grab.
    fn armed(&self, t: f64) -> bool {
        self.palm_shown.is_some_and(|at| t - at < GRAB_AFTER_PALM)
    }

    /// Not pointing for longer than a flicker: take hold afresh on return.
    fn away(&self, t: f64) -> bool {
        t - self.tip_at > GRACE
    }
}

enum Mode {
    Idle,
    Monitor,
    /// The left point holds the workspace. `grab`: where the fingertip was
    /// at the last [`Action::PanBegin`]; `sent`: the last pan sent; `gap`:
    /// the hand went unseen, so it takes hold afresh where it comes back.
    Canvas {
        grab: V2,
        sent: V2,
        gap: bool,
        tool: Option<Tool>,
        fit_pose: Option<Pose>,
    },
    /// The right point holds the selected pane. `last`: where the fingertip
    /// was in the previous frame it moved the pane; `held`: when the point
    /// was last seen.
    Pane {
        last: Option<V2>,
        held: f64,
        tool: Option<Tool>,
    },
}

impl Mode {
    fn name(&self) -> &'static str {
        match self {
            Mode::Idle => "",
            Mode::Monitor => "monitor",
            Mode::Canvas { tool: None, .. } => "pan",
            Mode::Canvas {
                tool: Some(Tool::Scale(_)),
                ..
            } => "zoom",
            Mode::Pane { tool: None, .. } => "move",
            Mode::Pane {
                tool: Some(Tool::Scale(_)),
                ..
            } => "resize",
            // The pane never holds a session swipe (see Tool::for_pose).
            Mode::Canvas {
                tool: Some(Tool::Session(_)),
                ..
            }
            | Mode::Pane {
                tool: Some(Tool::Session(_)),
                ..
            } => "session",
            Mode::Canvas {
                tool: Some(Tool::Font { .. }),
                ..
            }
            | Mode::Pane {
                tool: Some(Tool::Font { .. }),
                ..
            } => "font",
            Mode::Pane {
                tool: Some(Tool::Scroll(..)),
                ..
            }
            | Mode::Canvas {
                tool: Some(Tool::Scroll(..)),
                ..
            } => "scroll",
        }
    }
}

const L: usize = 0;
const R: usize = 1;

pub struct Gestures {
    hands: [Track; 2],
    mode: Mode,
    out: Vec<Action>,
    monitor_group: bool,
}

impl Default for Gestures {
    fn default() -> Self {
        Self {
            hands: Default::default(),
            mode: Mode::Idle,
            out: Vec::new(),
            monitor_group: false,
        }
    }
}

impl Gestures {
    /// Feed one frame's hands. `aspect` is frame width / height.
    pub fn update(&mut self, hands: &[Hand], aspect: f32, t: f64) -> Vec<Action> {
        for (i, side) in [Side::Left, Side::Right].into_iter().enumerate() {
            let hand = hands
                .iter()
                .filter(|h| h.side == side)
                .max_by(|a, b| a.score.total_cmp(&b.score));
            let canvas_tool = i == R && matches!(self.mode, Mode::Canvas { .. });
            let allow_clustered_v = i == L
                && (matches!(self.mode, Mode::Pane { .. })
                    || (self.monitor_group && matches!(self.mode, Mode::Idle | Mode::Monitor)));
            self.hands[i].update(hand, aspect, t, canvas_tool, allow_clustered_v);
        }
        self.continue_mode(t);
        if matches!(self.mode, Mode::Idle) {
            self.enter_mode(t);
        }
        std::mem::take(&mut self.out)
    }

    pub fn set_monitor_group(&mut self, enabled: bool) {
        self.monitor_group = enabled;
    }

    /// The gesture in progress, for the preview.
    pub fn mode(&self) -> &'static str {
        self.mode.name()
    }

    /// The settled pose of each hand, for the preview.
    pub fn pose(&self, side: Side) -> Option<Pose> {
        self.hands[if side == Side::Left { L } else { R }].posed()
    }

    /// What the rules see of one hand, for troubleshooting a recording.
    pub fn probe(&self, side: Side) -> Option<Probe> {
        let h = &self.hands[if side == Side::Left { L } else { R }];
        let f = h.feat()?;
        Some(Probe {
            raw: f.pose,
            pose: h.posed(),
            size: f.size,
            size_rate: h.size_rate,
            reach: f.tips.reach,
            groups: f.tips.groups,
        })
    }

    fn continue_mode(&mut self, t: f64) {
        let [left, right] = [&self.hands[L], &self.hands[R]];
        let out = &mut self.out;
        let done = match &mut self.mode {
            Mode::Idle => false,
            Mode::Monitor => {
                if !self.monitor_group || left.feat().is_none() || left.is(Pose::Open) {
                    true
                } else {
                    if left.fresh(t) && left.raw == Some(Pose::Two) && left.is(Pose::Two) {
                        out.push(Action::Monitor(left.feat().unwrap().monitor_point));
                    }
                    false
                }
            }
            Mode::Canvas {
                grab,
                sent,
                gap,
                tool,
                fit_pose,
            } => match left.feat().filter(|_| !left.is(Pose::Open)) {
                // Only an open palm or losing the hand lets go; other shapes
                // in between (a flicker, the hand opening) just hold still.
                None => true,
                Some(l) => {
                    let at = left.tip.unwrap_or(l.grip);
                    let pinch = right.feat().map_or(at, |r| r.grip);
                    let d = len2(sub2(at, pinch));
                    let ended = sync_tool(tool, right, d, t, Action::ZoomBegin, out);
                    if right.fresh(t) && right.posed() == right.raw {
                        let action = match right.raw {
                            Some(Pose::ThumbIndex) => Some(Action::Fit),
                            Some(Pose::Two) => Some(Action::FitAll),
                            _ => None,
                        };
                        if let Some(action) = action {
                            if *fit_pose != right.raw
                                && left.fresh(t)
                                && left.raw == Some(Pose::Point)
                            {
                                out.push(action);
                                *fit_pose = right.raw;
                            }
                        } else {
                            *fit_pose = None;
                        }
                    }
                    if !right.present {
                        *fit_pose = None;
                    }
                    // The left hand can drift while the right hand fits the view.
                    // Resume dragging from the fingertip at release.
                    if fit_pose.is_some() || !left.fresh(t) || left.away(t) {
                        *gap = true;
                    } else if let Some(tool) = tool {
                        if left.raw == Some(Pose::Point) && pinch_seen(right, tool, t) {
                            tool.update(d, pinch, t, Action::Zoom, out);
                        }
                    } else {
                        if ended || *gap {
                            // Take hold afresh where the fingertip is now,
                            // so nothing jumps after a zoom or a lost frame.
                            *grab = at;
                            *sent = [0.0, 0.0];
                            *gap = false;
                            out.push(Action::PanBegin);
                        }
                        let moved = sub2(at, *grab);
                        let dead = PAN_DEADZONE * l.size;
                        let far = len2(moved);
                        let pan = if far <= dead {
                            [0.0, 0.0]
                        } else {
                            scale2(moved, (far - dead) / far)
                        };
                        if len2(sub2(pan, *sent)) > PAN_SEND {
                            *sent = pan;
                            out.push(Action::Pan(pan));
                        }
                    }
                    false
                }
            },
            Mode::Pane { last, held, tool } => {
                // A pane-content drag owns the left hand until release. A
                // changed finger shape must not switch to resize or text size.
                let dragging = matches!(tool, Some(Tool::Scroll(..)));
                let released = dragging && (!left.fresh(t) || left.is(Pose::Open));
                if released {
                    *tool = None;
                    *last = None;
                }
                let f = right.feat().filter(|_| right.fresh(t));
                // During pose debounce the last confirmed point can outlive
                // the first open palm. Freeze the preview until release.
                if let Some(f) = f.filter(|_| right.is(Pose::Point) && right.raw == Some(Pose::Point)) {
                    if right.away(t) {
                        *last = None;
                    }
                    *held = t;
                    let at = right.tip.unwrap_or(f.grip);
                    let pinch = left.feat().map_or(at, |l| l.grip);
                    let d = len2(sub2(at, pinch));
                    if !dragging && (tool.is_some() || (left.fresh(t) && left.raw == left.posed())) && sync_tool(tool, left, d, t, Action::ResizeBegin, out) {
                        // Carry on carrying from where the fingertip is now.
                        *last = Some(at);
                    }
                    if let Some(tool) = tool {
                        if matches!(tool, Tool::Scroll(..)) {
                            if let Some(hand) = left.feat().filter(|_| left.fresh(t)) {
                                tool.update(d, hand.palm, t, Action::Resize, out);
                            }
                        } else if pinch_seen(left, tool, t) {
                            tool.update(d, pinch, t, Action::Resize, out);
                        }
                    } else {
                        // Back from a gap: carry on from where the hand is now.
                        let from = last.unwrap_or(at);
                        let moved = sub2(at, from);
                        *last = Some(at);
                        if len2(moved) > 0.0 {
                            out.push(Action::Move(moved));
                        }
                    }
                    false
                } else if f.is_some() && right.is(Pose::Open) {
                    // Only a clearly opened hand lets go.
                    out.push(Action::Drop);
                    true
                } else {
                    // Lost, or between poses: keep holding.
                    if f.is_none() {
                        *last = None;
                    }
                    if t - *held > PUT_DOWN_AFTER {
                        out.push(Action::Commit);
                        true
                    } else {
                        false
                    }
                }
            }
        };
        if done {
            self.mode = Mode::Idle;
        }
    }

    fn enter_mode(&mut self, t: f64) {
        let [left, right] = [&self.hands[L], &self.hands[R]];
        let mode = if let Some(l) = left
            .feat()
            .filter(|_| left.is(Pose::Point) && left.armed(t))
        {
            Some(Mode::Canvas {
                grab: left.tip.unwrap_or(l.grip),
                sent: [0.0, 0.0],
                gap: false,
                tool: None,
                fit_pose: None,
            })
        } else if let Some(r) = right
            .feat()
            .filter(|_| right.is(Pose::Point) && right.armed(t))
        {
            Some(Mode::Pane {
                last: Some(right.tip.unwrap_or(r.grip)),
                held: t,
                tool: None,
            })
        } else if self.monitor_group
            && left.fresh(t) && left.raw == Some(Pose::Two)
            && left.is(Pose::Two)
            && left.armed(t)
            && !right.is(Pose::Point)
        {
            Some(Mode::Monitor)
        } else {
            None
        };
        let Some(mode) = mode else { return };
        // One palm per grab.
        match &mode {
            Mode::Canvas { .. } => {
                self.out.push(Action::PanBegin);
                self.hands[L].palm_shown = None;
            }
            Mode::Pane { .. } => self.hands[R].palm_shown = None,
            Mode::Monitor => {
                self.out.push(Action::Monitor(left.feat().unwrap().monitor_point));
                self.hands[L].palm_shown = None;
            }
            Mode::Idle => {}
        }
        self.mode = mode;
        // A pinch already there starts its tool in this same frame.
        if matches!(self.mode, Mode::Canvas { .. } | Mode::Pane { .. }) {
            self.continue_mode(t);
        }
    }
}

/// The tool's pinch is in this very frame. While a pinch opens, the settled
/// pose lags behind by [`POSE_HOLD`]; those frames keep the last size rather
/// than measuring to wherever the parting fingers are.
fn pinch_seen(hand: &Track, tool: &Tool, t: f64) -> bool {
    hand.fresh(t) && hand.f.is_some_and(|f| f.pose == tool.pose())
}

#[cfg(test)]
#[path = "gesture_tests.rs"]
mod tests;
