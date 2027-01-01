//! The five fingertips and which of them touch.
//!
//! This is the simple input the gesture rules are built on: where each tip
//! is in the image, which tips are together, and how far each one reaches
//! out from the hand (folded into it, bent, or straight).

use crate::Hand;

/// Landmark index of each fingertip: thumb, index, middle, ring, pinky.
pub const TIPS: [usize; 5] = [4, 8, 12, 16, 20];

/// Tips closer than this many hand sizes touch.
pub const TOUCH: f32 = 0.25;
/// Knuckle of each finger, the same order as [`TIPS`].
const KNUCKLES: [usize; 5] = [2, 5, 9, 13, 17];
/// A tip nearer the wrist than this many times its knuckle is folded in…
pub const FOLDED: f32 = 1.2;
/// …and one further out than this is straight. In between it is bent.
pub const STRAIGHT: f32 = 1.5;

/// How far a finger reaches out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bend {
    Folded,
    Bent,
    Straight,
}

/// One hand's fingertips.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tips {
    /// Image positions, in frame heights (x scaled by the frame's aspect).
    pub points: [[f32; 2]; 5],
    /// Touch group of each tip: 0 = touches no other tip; tips that share a
    /// number touch, directly or through another tip of the group.
    pub groups: [u8; 5],
    /// The hand's size in the image, in frame heights; distances are judged against it.
    pub size: f32,
    /// Tip-to-wrist distance over knuckle-to-wrist distance: about 1.8 for a
    /// straight finger, under 1 for one folded into the palm.
    pub reach: [f32; 5],
}

impl Tips {
    /// Whether two fingers (0 = thumb … 4 = pinky) are in the same touch group.
    pub fn together(&self, a: usize, b: usize) -> bool {
        self.groups[a] != 0 && self.groups[a] == self.groups[b]
    }

    /// How many tips touch at least one other tip.
    pub fn touching(&self) -> usize {
        self.groups.iter().filter(|&&g| g != 0).count()
    }

    pub fn bend(&self, finger: usize) -> Bend {
        match self.reach[finger] {
            r if r < FOLDED => Bend::Folded,
            r if r > STRAIGHT => Bend::Straight,
            _ => Bend::Bent,
        }
    }
}

/// The hand's size in the image: the longer of the palm's length (wrist to
/// middle knuckle) and width (index to pinky knuckle). Curling the fingers
/// does not change it, and one of the two stays long however the palm turns.
pub fn hand_size(hand: &Hand, aspect: f32) -> f32 {
    let p = |i: usize| [hand.points[i][0] * aspect, hand.points[i][1]];
    let d = |a: usize, b: usize| (p(a)[0] - p(b)[0]).hypot(p(a)[1] - p(b)[1]);
    d(0, 9).max(d(5, 17)).max(1e-4)
}

pub fn fingertips(hand: &Hand, aspect: f32) -> Tips {
    let size = hand_size(hand, aspect);
    let image = |i: usize| [hand.points[i][0] * aspect, hand.points[i][1]];
    let from_wrist = |i: usize| {
        let (p, w) = (image(i), image(0));
        (p[0] - w[0]).hypot(p[1] - w[1])
    };
    let points = TIPS.map(image);
    let reach = std::array::from_fn(|f| from_wrist(TIPS[f]) / from_wrist(KNUCKLES[f]).max(1e-4));
    // Union-find over the touching pairs.
    let mut root: [usize; 5] = [0, 1, 2, 3, 4];
    fn find(root: &mut [usize; 5], mut i: usize) -> usize {
        while root[i] != i {
            root[i] = root[root[i]];
            i = root[i];
        }
        i
    }
    for a in 0..5 {
        for b in a + 1..5 {
            let d = (points[a][0] - points[b][0]).hypot(points[a][1] - points[b][1]);
            if d < TOUCH * size {
                let (ra, rb) = (find(&mut root, a), find(&mut root, b));
                root[ra] = rb;
            }
        }
    }
    let mut groups = [0u8; 5];
    let mut next = 0u8;
    for a in 0..5 {
        if groups[a] != 0 {
            continue;
        }
        let members: Vec<usize> = (0..5)
            .filter(|&b| find(&mut root, b) == find(&mut root, a))
            .collect();
        if members.len() > 1 {
            next += 1;
            for b in members {
                groups[b] = next;
            }
        }
    }
    Tips {
        points,
        groups,
        size,
        reach,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Side;

    /// A hand with a 0.2-tall palm and its tips placed by hand.
    fn hand(tips: [[f32; 2]; 5]) -> Hand {
        let mut points = [[0.0; 3]; 21];
        points[0] = [0.5, 0.8, 0.0];
        points[2] = [0.44, 0.72, 0.0];
        points[5] = [0.45, 0.6, 0.0];
        points[9] = [0.5, 0.6, 0.0];
        points[13] = [0.54, 0.61, 0.0];
        points[17] = [0.57, 0.62, 0.0];
        for (f, &i) in TIPS.iter().enumerate() {
            points[i] = [tips[f][0], tips[f][1], 0.0];
        }
        Hand {
            side: Side::Right,
            points,
            world: [[0.0; 3]; 21],
            score: 1.0,
        }
    }

    #[test]
    fn touching_tips_share_a_group_and_lone_tips_have_none() {
        // Thumb on the index tip (a pinch); the other three apart.
        let pinch = fingertips(
            &hand([
                [0.40, 0.50],
                [0.41, 0.50],
                [0.50, 0.35],
                [0.56, 0.37],
                [0.62, 0.42],
            ]),
            1.0,
        );
        assert!(pinch.together(0, 1));
        assert_eq!(pinch.groups[2..], [0, 0, 0]);
        assert_eq!(pinch.touching(), 2);
        // A fist: every tip in one bunch, joined through its neighbours.
        let fist = fingertips(
            &hand([
                [0.48, 0.62],
                [0.50, 0.60],
                [0.53, 0.60],
                [0.56, 0.61],
                [0.59, 0.62],
            ]),
            1.0,
        );
        assert!((0..5).all(|f| fist.together(0, f)), "{fist:?}");
        // An open hand: nothing touches.
        let open = fingertips(
            &hand([
                [0.30, 0.55],
                [0.42, 0.30],
                [0.50, 0.26],
                [0.58, 0.29],
                [0.66, 0.36],
            ]),
            1.0,
        );
        assert_eq!(open.groups, [0; 5]);
        assert!((1..5).all(|f| open.bend(f) == Bend::Straight), "{open:?}");
        assert!((1..5).all(|f| fist.bend(f) == Bend::Folded), "{fist:?}");
    }
}
