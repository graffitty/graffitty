//! Webcam hand tracking and workspace gestures.
//!
//! [`HandTracker`] runs MediaPipe's palm detector and hand landmark model
//! (ONNX, through ONNX Runtime) on camera frames. [`Gestures`] turns the hands it
//! finds into workspace [`Action`]s. Neither touches the camera or the UI.
//!
//! The model is not part of the app: [`model::Store`] downloads and checks it.

mod fingertips;
mod gesture;
#[cfg(feature = "inference")]
mod landmark;
pub mod model;
#[cfg(feature = "inference")]
mod palm;
pub mod recording;
#[cfg(feature = "inference")]
mod tracker;

pub use fingertips::{Bend, FOLDED, STRAIGHT, TIPS, TOUCH, Tips, fingertips, hand_size};
pub use gesture::{Action, Gestures, Pose, Probe};
#[cfg(feature = "inference")]
pub use tracker::HandTracker;
#[doc(hidden)]
#[cfg(feature = "inference")]
pub use tracker::environment as onnx_environment;

/// The user's actual hand, not the model's raw label.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Left,
    Right,
}

impl Side {
    pub fn name(self) -> &'static str {
        match self {
            Side::Left => "left",
            Side::Right => "right",
        }
    }
}

/// One hand seen in a mirrored (selfie) frame.
#[derive(Clone, Debug)]
pub struct Hand {
    pub side: Side,
    /// MediaPipe's 21 landmarks: x and y normalized to 0..1 over the frame,
    /// z relative to the wrist in the same scale as x.
    pub points: [[f32; 3]; 21],
    /// The same landmarks in metres around the hand's centre, with the frame's
    /// axes: x right, y down, z away from the camera.
    pub world: [[f32; 3]; 21],
    pub score: f32,
}

/// A borrowed RGB8 frame, already mirrored so it reads like a mirror.
#[derive(Clone, Copy)]
pub struct Frame<'a> {
    pub width: usize,
    pub height: usize,
    pub rgb: &'a [u8],
}

impl Frame<'_> {
    /// Bilinear sample of channel values 0..1; black outside the frame.
    fn sample(&self, x: f32, y: f32) -> [f32; 3] {
        let x = x - 0.5;
        let y = y - 0.5;
        let x0 = x.floor();
        let y0 = y.floor();
        let fx = x - x0;
        let fy = y - y0;
        let (x0, y0) = (x0 as isize, y0 as isize);
        let mut out = [0.0; 3];
        for (dy, wy) in [(0, 1.0 - fy), (1, fy)] {
            for (dx, wx) in [(0, 1.0 - fx), (1, fx)] {
                let (px, py) = (x0 + dx, y0 + dy);
                if px < 0 || py < 0 || px >= self.width as isize || py >= self.height as isize {
                    continue;
                }
                let i = (py as usize * self.width + px as usize) * 3;
                let w = wx * wy / 255.0;
                for (c, value) in out.iter_mut().enumerate() {
                    *value += self.rgb[i + c] as f32 * w;
                }
            }
        }
        out
    }
}
