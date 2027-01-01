//! Hand recordings: the last few seconds of tracked hands, saved on request
//! so a gesture that did not work can be replayed through [`Gestures`]
//! exactly as it happened.
//!
//! One JSON object per line, one line per camera frame. Only landmarks, no
//! camera images. Replay one with `cargo run -p graffitty-hand-tracking
//! --example replay -- FILE`.
//!
//! [`Gestures`]: crate::Gestures

use crate::{Action, Hand, Side};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::io::{BufRead, Write};
use std::path::Path;

/// How much a recording keeps.
pub const RECORD_SECONDS: f64 = 30.0;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RecordedHand {
    pub side: Side,
    pub score: f32,
    pub points: Vec<[f32; 3]>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RecordedFrame {
    /// Seconds since the camera started.
    pub t: f64,
    /// Frame width / height.
    pub aspect: f32,
    pub hands: Vec<RecordedHand>,
    /// What the app recognised, for comparison with a replay.
    pub mode: String,
    pub actions: Vec<String>,
}

impl RecordedFrame {
    pub fn hands(&self) -> Vec<Hand> {
        self.hands
            .iter()
            .filter(|h| h.points.len() == 21)
            .map(|h| Hand {
                side: h.side,
                points: std::array::from_fn(|i| h.points[i]),
                world: [[0.0; 3]; 21],
                score: h.score,
            })
            .collect()
    }
}

/// The newest [`RECORD_SECONDS`] of frames.
#[derive(Default)]
pub struct Recorder {
    frames: VecDeque<RecordedFrame>,
}

impl Recorder {
    pub fn push(&mut self, t: f64, aspect: f32, hands: &[Hand], mode: &str, actions: &[Action]) {
        self.frames.push_back(RecordedFrame {
            t,
            aspect,
            hands: hands
                .iter()
                .map(|h| RecordedHand {
                    side: h.side,
                    score: h.score,
                    points: h.points.to_vec(),
                })
                .collect(),
            mode: mode.to_owned(),
            actions: actions.iter().map(|a| a.name().to_owned()).collect(),
        });
        while self
            .frames
            .front()
            .is_some_and(|f| t - f.t > RECORD_SECONDS)
        {
            self.frames.pop_front();
        }
    }

    /// Writes the frames kept so far, creating the folder if needed.
    pub fn save(&self, path: &Path) -> std::io::Result<usize> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut out = std::io::BufWriter::new(std::fs::File::create(path)?);
        for frame in &self.frames {
            serde_json::to_writer(&mut out, frame)?;
            out.write_all(b"\n")?;
        }
        out.flush()?;
        Ok(self.frames.len())
    }
}

pub fn read(path: &Path) -> std::io::Result<Vec<RecordedFrame>> {
    let file = std::io::BufReader::new(std::fs::File::open(path)?);
    file.lines()
        .filter(|l| l.as_ref().map_or(true, |l| !l.trim().is_empty()))
        .map(|l| serde_json::from_str(&l?).map_err(std::io::Error::other))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_recording_reads_back_and_keeps_only_the_newest_seconds() {
        let hand = Hand {
            side: Side::Left,
            points: std::array::from_fn(|i| [i as f32 * 0.01, 0.5, 0.0]),
            world: [[0.0; 3]; 21],
            score: 0.9,
        };
        let mut recorder = Recorder::default();
        for i in 0..=40 {
            recorder.push(i as f64, 1.5, std::slice::from_ref(&hand), "pan", &[Action::Fit]);
        }
        let path =
            std::env::temp_dir().join(format!("hand-recording-{}.jsonl", std::process::id()));
        assert_eq!(recorder.save(&path).unwrap(), 31);
        let frames = read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(frames.len(), 31);
        assert_eq!(frames[0].t, 10.0);
        assert_eq!(frames[0].actions, ["fit"]);
        let back = frames[0].hands();
        assert_eq!(back[0].side, Side::Left);
        assert_eq!(back[0].points, hand.points);
    }
}
