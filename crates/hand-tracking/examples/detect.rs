//! Run the tracker on an image with a downloaded model:
//! `cargo run --release --example detect -- IMAGE PALM.onnx LANDMARK.onnx [mirror]`.

use graffitty_hand_tracking::{Frame, Gestures, HandTracker};
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 4 {
        eprintln!("usage: detect IMAGE PALM.onnx LANDMARK.onnx [mirror]");
        std::process::exit(2);
    }
    let (palm, landmark) = (std::fs::read(&args[2]).unwrap(), std::fs::read(&args[3]).unwrap());
    let mut tracker = HandTracker::new(&palm, &landmark).unwrap();
    let mut img = image::open(&args[1]).unwrap().to_rgb8();
    if args.get(4).is_some_and(|a| a == "mirror") {
        img = image::imageops::flip_horizontal(&img);
    }
    let frame = Frame {
        width: img.width() as usize,
        height: img.height() as usize,
        rgb: img.as_raw(),
    };
    let mut gestures = Gestures::default();
    for pass in 0..3 {
        let t = Instant::now();
        let hands = tracker.process(&frame).unwrap();
        let elapsed = t.elapsed();
        gestures.update(
            &hands,
            frame.width as f32 / frame.height as f32,
            pass as f64 / 10.0,
        );
        println!("pass {pass}: {} hand(s) in {elapsed:?}", hands.len());
        for h in &hands {
            let px = |i: usize| {
                (
                    h.points[i][0] * frame.width as f32,
                    h.points[i][1] * frame.height as f32,
                )
            };
            let w = &h.world;
            let d = |a: usize| [w[a][0] - w[0][0], w[a][1] - w[0][1], w[a][2] - w[0][2]];
            let (u, v) = (d(5), d(17));
            let n = [
                u[1] * v[2] - u[2] * v[1],
                u[2] * v[0] - u[0] * v[2],
                u[0] * v[1] - u[1] * v[0],
            ];
            let k = if h.side == graffitty_hand_tracking::Side::Right {
                -1.0
            } else {
                1.0
            } / (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            println!(
                "  {:?} score {:.2} wrist {:?} index tip {:?} pose {:?} palm out {:.2?}",
                h.side,
                h.score,
                px(0),
                px(8),
                gestures.pose(h.side),
                n.map(|c| c * k)
            );
        }
    }
}
