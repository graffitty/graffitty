//! Hand landmark crop geometry (MediaPipe hand_landmark, 224 px).
//!
//! The model sees a square crop rotated so the hand points up. The crop
//! comes from a detected palm on the first frame and from the previous
//! landmarks afterwards, the way MediaPipe tracks hands.

use crate::Frame;
use crate::palm::Palm;
use std::f32::consts::{PI, TAU};

pub const INPUT: usize = 224;

/// A square crop of the frame: centre and side in pixels, rotation in radians
/// (crop "up" maps to `rotate([0, -1], angle)` in the frame).
#[derive(Clone, Copy, Debug)]
pub struct Roi {
    pub center: [f32; 2],
    pub size: f32,
    pub angle: f32,
}

fn rotate(p: [f32; 2], angle: f32) -> [f32; 2] {
    let (s, c) = angle.sin_cos();
    [c * p[0] - s * p[1], s * p[0] + c * p[1]]
}

fn normalize(angle: f32) -> f32 {
    angle - TAU * ((angle + PI) / TAU).floor()
}

/// Rotation that turns the wrist → finger-base direction to point up.
fn uprightness(wrist: [f32; 2], base: [f32; 2]) -> f32 {
    normalize(PI / 2.0 - (-(base[1] - wrist[1])).atan2(base[0] - wrist[0]))
}

/// MediaPipe's RectTransformation: shift along the hand, square, enlarge.
fn transform(center: [f32; 2], size: [f32; 2], angle: f32, scale: f32, shift_y: f32) -> Roi {
    let shift = rotate([0.0, size[1] * shift_y], angle);
    Roi {
        center: [center[0] + shift[0], center[1] + shift[1]],
        size: size[0].max(size[1]) * scale,
        angle,
    }
}

pub fn roi_from_palm(palm: &Palm) -> Roi {
    let angle = uprightness(palm.keypoints[0], palm.keypoints[2]);
    transform(palm.center, palm.size, angle, 2.6, -0.5)
}

/// Next frame's crop from this frame's landmarks (pixels).
pub fn roi_from_landmarks(points: &[[f32; 3]; 21]) -> Roi {
    let p = |i: usize| [points[i][0], points[i][1]];
    let mid = |a: [f32; 2], b: [f32; 2]| [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
    let angle = uprightness(p(0), mid(mid(p(5), p(13)), p(9)));
    const PARTIAL: [usize; 12] = [0, 1, 2, 3, 5, 6, 9, 10, 13, 14, 17, 18];
    let bounds = |pts: &mut dyn Iterator<Item = [f32; 2]>| {
        let mut lo = [f32::MAX; 2];
        let mut hi = [f32::MIN; 2];
        for q in pts {
            for i in 0..2 {
                lo[i] = lo[i].min(q[i]);
                hi[i] = hi[i].max(q[i]);
            }
        }
        (lo, hi)
    };
    let (lo, hi) = bounds(&mut PARTIAL.iter().map(|&i| p(i)));
    let axis = mid(lo, hi);
    let (lo, hi) = bounds(
        &mut PARTIAL
            .iter()
            .map(|&i| rotate([p(i)[0] - axis[0], p(i)[1] - axis[1]], -angle)),
    );
    let c = rotate(mid(lo, hi), angle);
    transform(
        [c[0] + axis[0], c[1] + axis[1]],
        [hi[0] - lo[0], hi[1] - lo[1]],
        angle,
        2.0,
        -0.1,
    )
}

/// Sample the crop as RGB 0..1 NHWC.
pub fn crop(frame: &Frame, roi: &Roi, out: &mut [f32]) {
    let step = roi.size / INPUT as f32;
    for v in 0..INPUT {
        for u in 0..INPUT {
            let offset = [
                (u as f32 + 0.5) * step - roi.size / 2.0,
                (v as f32 + 0.5) * step - roi.size / 2.0,
            ];
            let d = rotate(offset, roi.angle);
            let rgb = frame.sample(roi.center[0] + d[0], roi.center[1] + d[1]);
            out[(v * INPUT + u) * 3..][..3].copy_from_slice(&rgb);
        }
    }
}

/// Model landmarks (crop pixels) → frame pixels.
pub fn project(roi: &Roi, raw: &[f32]) -> [[f32; 3]; 21] {
    let scale = roi.size / INPUT as f32;
    std::array::from_fn(|i| {
        let x = (raw[i * 3] - INPUT as f32 / 2.0) * scale;
        let y = (raw[i * 3 + 1] - INPUT as f32 / 2.0) * scale;
        let d = rotate([x, y], roi.angle);
        [
            roi.center[0] + d[0],
            roi.center[1] + d[1],
            raw[i * 3 + 2] * scale,
        ]
    })
}

/// World landmarks are in the crop's orientation; turn them back upright.
pub fn unrotate_world(roi: &Roi, raw: &[f32]) -> [[f32; 3]; 21] {
    std::array::from_fn(|i| {
        let d = rotate([raw[i * 3], raw[i * 3 + 1]], roi.angle);
        [d[0], d[1], raw[i * 3 + 2]]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An upright hand: wrist below, fingers up the frame.
    fn upright(center: [f32; 2], len: f32) -> [[f32; 3]; 21] {
        std::array::from_fn(|i| {
            let finger = i.saturating_sub(1) / 4;
            let joint = (i.saturating_sub(1) % 4) as f32;
            if i == 0 {
                return [center[0], center[1] + len / 2.0, 0.0];
            }
            let x = center[0] + (finger as f32 - 2.0) * len * 0.2;
            [x, center[1] - joint * len * 0.15, 0.0]
        })
    }

    #[test]
    fn landmark_crops_follow_the_hand_rotation() {
        let pts = upright([100.0, 100.0], 80.0);
        let roi = roi_from_landmarks(&pts);
        assert!(roi.angle.abs() < 1e-4, "{roi:?}");
        // Turn the hand 90° clockwise (fingers pointing right).
        let turned: [[f32; 3]; 21] = std::array::from_fn(|i| {
            let d = rotate([pts[i][0] - 100.0, pts[i][1] - 100.0], PI / 2.0);
            [100.0 + d[0], 100.0 + d[1], 0.0]
        });
        let roi2 = roi_from_landmarks(&turned);
        assert!((roi2.angle - PI / 2.0).abs() < 1e-4, "{roi2:?}");
        assert!((roi2.size - roi.size).abs() < 1e-3);
        // Crop up = finger direction.
        let up = rotate([0.0, -1.0], roi2.angle);
        assert!((up[0] - 1.0).abs() < 1e-4 && up[1].abs() < 1e-4);
    }

    #[test]
    fn projection_inverts_the_crop() {
        let roi = Roi {
            center: [300.0, 200.0],
            size: 112.0,
            angle: 0.7,
        };
        let mut raw = vec![0.0; 63];
        raw[0] = INPUT as f32 / 2.0;
        raw[1] = INPUT as f32 / 2.0;
        raw[3] = INPUT as f32 / 2.0;
        raw[4] = 0.0; // top edge of the crop
        let p = project(&roi, &raw);
        assert!((p[0][0] - 300.0).abs() < 1e-3 && (p[0][1] - 200.0).abs() < 1e-3);
        let up = rotate([0.0, -56.0], 0.7);
        assert!((p[1][0] - 300.0 - up[0]).abs() < 1e-3 && (p[1][1] - 200.0 - up[1]).abs() < 1e-3);
    }
}
