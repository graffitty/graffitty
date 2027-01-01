//! Per-frame hand tracking: detect palms when a hand is missing, then follow
//! each hand with the landmark model.

use crate::landmark::{self, Roi};
use crate::palm;
use crate::{Frame, Hand, Side};
use ort::environment::Environment;
use ort::session::Session;
use ort::value::TensorRef;

/// Below this the landmark model says there is no hand in the crop.
const PRESENCE: f32 = 0.5;
/// Run the palm detector at most this often while a hand is missing.
const DETECT_EVERY: u64 = 3;
/// Second try for a fresh palm whose crop missed the hand.
const WIDER: f32 = 1.6;

pub struct HandTracker {
    _env: Environment,
    palm: Session,
    landmark: Session,
    anchors: Vec<[f32; 2]>,
    tracked: Vec<Roi>,
    frames: u64,
    palm_input: Vec<f32>,
    crop_input: Vec<f32>,
}

/// ONNX Runtime allows one environment per process, ever: keep it for every
/// tracker (the camera can be turned off and on again).
pub fn environment() -> Result<Environment, String> {
    static ENV: std::sync::OnceLock<Result<Environment, String>> = std::sync::OnceLock::new();
    ENV.get_or_init(|| {
        #[cfg(windows)]
        let builder = {
            // Load only the CPU runtime staged beside the executable.
            let dll = std::env::current_exe()
                .map_err(|e| format!("ONNX Runtime executable path: {e}"))?
                .with_file_name("onnxruntime.dll");
            ort::init_from(dll).map_err(|e| format!("ONNX Runtime: {e}"))?
        };
        #[cfg(not(windows))]
        let builder = ort::init();
        builder
            .with_name("graffitty-hands")
            .with_telemetry(false)
            .build()
            .map_err(|e| format!("ONNX Runtime: {e}"))
    })
    .clone()
}

/// ONNX Runtime on the CPU: for models this small it beats Core ML's GPU
/// path, whose dispatch costs more than the work (see the crate's bench).
fn session(env: &Environment, bytes: &[u8]) -> ort::Result<Session> {
    Session::builder(env)?
        .with_intra_threads(1)?
        .with_inter_threads(1)?
        .commit_from_memory(bytes)
}

/// Run on an NHWC RGB input and copy out every output.
fn run(session: &mut Session, input: &[f32], size: usize) -> Result<Vec<Vec<f32>>, String> {
    let tensor =
        TensorRef::from_array_view(([1usize, size, size, 3], input)).map_err(|e| e.to_string())?;
    let outputs = session
        .run(ort::inputs![tensor])
        .map_err(|e| e.to_string())?;
    outputs
        .iter()
        .map(|(_, value)| {
            value
                .try_extract_tensor::<f32>()
                .map(|(_, data)| data.to_vec())
                .map_err(|e| e.to_string())
        })
        .collect()
}

fn probability(v: f32) -> f32 {
    // The converted models emit either probabilities or logits.
    if (0.0..=1.0).contains(&v) {
        v
    } else {
        1.0 / (1.0 + (-v).exp())
    }
}

impl HandTracker {
    /// A tracker on the two networks of a checked download (`model::Store::load`).
    pub fn new(palm_onnx: &[u8], landmark_onnx: &[u8]) -> Result<Self, String> {
        let env = environment()?;
        Ok(Self {
            palm: session(&env, palm_onnx).map_err(|e| format!("palm model: {e}"))?,
            landmark: session(&env, landmark_onnx).map_err(|e| format!("landmark model: {e}"))?,
            _env: env,
            anchors: palm::anchors(),
            tracked: Vec::new(),
            frames: 0,
            palm_input: vec![0.0; palm::INPUT * palm::INPUT * 3],
            crop_input: vec![0.0; landmark::INPUT * landmark::INPUT * 3],
        })
    }

    /// Find up to two hands in a mirrored frame.
    pub fn process(&mut self, frame: &Frame) -> Result<Vec<Hand>, String> {
        self.frames += 1;
        // (crop, came from the palm detector)
        let mut rois: Vec<(Roi, bool)> = std::mem::take(&mut self.tracked)
            .into_iter()
            .map(|r| (r, false))
            .collect();
        if rois.len() < 2 && (rois.is_empty() || self.frames.is_multiple_of(DETECT_EVERY)) {
            for palm in self.detect(frame)? {
                let roi = landmark::roi_from_palm(&palm);
                let known = rois.iter().any(|(r, _)| {
                    let d = (r.center[0] - roi.center[0]).hypot(r.center[1] - roi.center[1]);
                    d < r.size.max(roi.size) * 0.4
                });
                if !known && rois.len() < 2 {
                    rois.push((roi, true));
                }
            }
        }
        let mut found: Vec<(Hand, Roi, f32)> = Vec::new();
        for (roi, detected) in rois {
            let mut hit = self.landmarks(frame, &roi)?;
            if hit.is_none() && detected {
                // A blurry palm box can come out small enough to cut off the fingers.
                hit = self.landmarks(
                    frame,
                    &Roi {
                        size: roi.size * WIDER,
                        ..roi
                    },
                )?;
            }
            let Some((hand, right)) = hit else { continue };
            let next = landmark::roi_from_landmarks(&hand.points);
            // Two crops locked onto the same hand: keep the surer one.
            if let Some(i) = found.iter().position(|(_, r, _)| {
                (r.center[0] - next.center[0]).hypot(r.center[1] - next.center[1])
                    < r.size.max(next.size) * 0.3
            }) {
                if found[i].0.score >= hand.score {
                    continue;
                }
                found.remove(i);
            }
            found.push((hand, next, right));
        }
        // One hand of each: if the model calls both the same, trust position
        // (a mirrored frame shows the right hand on the right).
        if found.len() == 2 && found[0].0.side == found[1].0.side {
            let right = if found[0].0.points[0][0] > found[1].0.points[0][0] {
                0
            } else {
                1
            };
            found[right].0.side = Side::Right;
            found[1 - right].0.side = Side::Left;
        }
        let (w, h) = (frame.width as f32, frame.height as f32);
        let mut hands = Vec::with_capacity(found.len());
        for (mut hand, roi, _) in found {
            self.tracked.push(roi);
            for p in &mut hand.points {
                *p = [p[0] / w, p[1] / h, p[2] / w];
            }
            hands.push(hand);
        }
        Ok(hands)
    }

    fn detect(&mut self, frame: &Frame) -> Result<Vec<palm::Palm>, String> {
        let lb = palm::letterbox(frame, &mut self.palm_input);
        let out = run(&mut self.palm, &self.palm_input, palm::INPUT)?;
        let mut palms = palm::decode(&out[0], &out[1], &self.anchors, lb);
        palms.truncate(2);
        Ok(palms)
    }

    /// Landmarks in frame pixels, plus the model's right-hand probability.
    fn landmarks(&mut self, frame: &Frame, roi: &Roi) -> Result<Option<(Hand, f32)>, String> {
        landmark::crop(frame, roi, &mut self.crop_input);
        let out = run(&mut self.landmark, &self.crop_input, landmark::INPUT)?;
        if out.len() < 4 || out[0].len() < 63 || out[3].len() < 63 {
            return Err("unexpected landmark model outputs".into());
        }
        let presence = probability(out[1][0]);
        if presence < PRESENCE {
            return Ok(None);
        }
        let right = probability(out[2][0]);
        let hand = Hand {
            side: side(right),
            points: landmark::project(roi, &out[0]),
            world: landmark::unrotate_world(roi, &out[3]),
            score: presence,
        };
        Ok(Some((hand, right)))
    }
}

/// The model labels the hand as seen in an unmirrored photo. Frames here are
/// mirrored, which turns a right hand into what looks like a left one.
fn side(model_right: f32) -> Side {
    if model_right > 0.5 {
        Side::Left
    } else {
        Side::Right
    }
}

#[cfg(test)]
mod tests {
    /// The camera can be switched off and on: every tracker shares one runtime.
    #[test]
    fn the_runtime_environment_is_shared() {
        assert!(super::environment().is_ok());
        assert!(super::environment().is_ok());
    }
}
