//! Palm detector pre- and post-processing (MediaPipe palm_detection, 192 px).

use crate::Frame;

pub const INPUT: usize = 192;
const SCORE: f32 = 0.5;
const OVERLAP: f32 = 0.3;

/// A palm in source pixels.
#[derive(Clone, Copy, Debug)]
pub struct Palm {
    pub center: [f32; 2],
    pub size: [f32; 2],
    /// Wrist, index/middle/ring/pinky bases, two thumb joints.
    pub keypoints: [[f32; 2]; 7],
    pub score: f32,
}

/// SSD anchors: a 24×24 grid with 2 anchors per cell, then 12×12 with 6.
pub fn anchors() -> Vec<[f32; 2]> {
    let mut out = Vec::with_capacity(2016);
    for (grid, per_cell) in [(24usize, 2usize), (12, 6)] {
        for y in 0..grid {
            for x in 0..grid {
                let anchor = [
                    (x as f32 + 0.5) / grid as f32,
                    (y as f32 + 0.5) / grid as f32,
                ];
                out.extend(std::iter::repeat_n(anchor, per_cell));
            }
        }
    }
    out
}

/// Maps letterboxed input pixels back to source pixels.
#[derive(Clone, Copy, Debug)]
pub struct Letterbox {
    scale: f32,
    pad: [f32; 2],
}

impl Letterbox {
    fn source(&self, p: [f32; 2]) -> [f32; 2] {
        [
            (p[0] - self.pad[0]) / self.scale,
            (p[1] - self.pad[1]) / self.scale,
        ]
    }
}

/// Fit the frame into the square input (black bars), as RGB 0..1 NHWC.
pub fn letterbox(frame: &Frame, out: &mut [f32]) -> Letterbox {
    let scale = INPUT as f32 / frame.width.max(frame.height) as f32;
    let pad = [
        (INPUT as f32 - frame.width as f32 * scale) / 2.0,
        (INPUT as f32 - frame.height as f32 * scale) / 2.0,
    ];
    let lb = Letterbox { scale, pad };
    for v in 0..INPUT {
        for u in 0..INPUT {
            let [x, y] = lb.source([u as f32 + 0.5, v as f32 + 0.5]);
            let rgb = frame.sample(x, y);
            out[(v * INPUT + u) * 3..][..3].copy_from_slice(&rgb);
        }
    }
    lb
}

/// Decode raw `[2016, 18]` boxes and `[2016]` logits into palms, best first.
pub fn decode(boxes: &[f32], logits: &[f32], anchors: &[[f32; 2]], lb: Letterbox) -> Vec<Palm> {
    let size = INPUT as f32;
    let mut palms: Vec<Palm> = Vec::new();
    for (i, anchor) in anchors.iter().enumerate() {
        let score = 1.0 / (1.0 + (-logits[i].clamp(-100.0, 100.0)).exp());
        if score < SCORE {
            continue;
        }
        let raw = &boxes[i * 18..][..18];
        let point = |dx: f32, dy: f32| {
            lb.source([
                (dx / size + anchor[0]) * size,
                (dy / size + anchor[1]) * size,
            ])
        };
        let mut keypoints = [[0.0; 2]; 7];
        for (k, kp) in keypoints.iter_mut().enumerate() {
            *kp = point(raw[4 + 2 * k], raw[5 + 2 * k]);
        }
        palms.push(Palm {
            center: point(raw[0], raw[1]),
            size: [raw[2] / lb.scale, raw[3] / lb.scale],
            keypoints,
            score,
        });
    }
    palms.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut kept: Vec<Palm> = Vec::new();
    for palm in palms {
        if kept.iter().all(|k| iou(k, &palm) < OVERLAP) {
            kept.push(palm);
        }
    }
    kept
}

fn iou(a: &Palm, b: &Palm) -> f32 {
    let lo = |p: &Palm, i: usize| p.center[i] - p.size[i] / 2.0;
    let hi = |p: &Palm, i: usize| p.center[i] + p.size[i] / 2.0;
    let overlap = |i: usize| (hi(a, i).min(hi(b, i)) - lo(a, i).max(lo(b, i))).max(0.0);
    let inter = overlap(0) * overlap(1);
    inter / (a.size[0] * a.size[1] + b.size[0] * b.size[1] - inter).max(1e-6)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anchors_match_the_detector_layout() {
        let a = anchors();
        assert_eq!(a.len(), 2016);
        assert_eq!(a[0], [0.5 / 24.0, 0.5 / 24.0]);
        assert_eq!(a[2], [1.5 / 24.0, 0.5 / 24.0]);
        assert_eq!(a[1152], [0.5 / 12.0, 0.5 / 12.0]);
        assert_eq!(a[1157], [0.5 / 12.0, 0.5 / 12.0]);
        assert_eq!(a[1158], [1.5 / 12.0, 0.5 / 12.0]);
    }

    #[test]
    fn decoding_undoes_the_letterbox_and_drops_overlaps() {
        let anchors = anchors();
        let mut boxes = vec![0.0; 2016 * 18];
        let mut logits = vec![-10.0; 2016];
        // Two anchors on the same cell and one far away.
        for (i, logit) in [(0usize, 3.0), (1, 2.0), (1500, 1.0)] {
            logits[i] = logit;
            boxes[i * 18 + 2] = 20.0;
            boxes[i * 18 + 3] = 20.0;
        }
        // A 384×192 frame letterboxes to scale 0.5 with 48 px bars on top and bottom.
        let lb = Letterbox {
            scale: 0.5,
            pad: [0.0, 48.0],
        };
        let palms = decode(&boxes, &logits, &anchors, lb);
        assert_eq!(palms.len(), 2);
        assert!((palms[0].center[0] - 8.0).abs() < 1e-3, "{:?}", palms[0]);
        assert!((palms[0].center[1] - (4.0 - 48.0) / 0.5).abs() < 1e-3);
        assert!((palms[0].size[0] - 40.0).abs() < 1e-3);
    }
}
