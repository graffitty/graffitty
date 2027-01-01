//! Replays a hand recording through the gesture rules and prints what they
//! saw, frame by frame.
//!
//!     cargo run -p graffitty-hand-tracking --example replay -- FILE [--all]
//!
//! REPLAY_VALUES=1 also prints each replayed action with its value.
//!
//! Without --all only frames with an open hand or an action
//! are printed.

use graffitty_hand_tracking::recording::read;
use graffitty_hand_tracking::{Gestures, Pose, Side};
use std::path::PathBuf;

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(path) = args.next().map(PathBuf::from) else {
        eprintln!("usage: replay FILE [--all]");
        std::process::exit(2);
    };
    let options: Vec<_> = args.collect();
    let all = options.iter().any(|a| a == "--all");
    let frames = read(&path).unwrap_or_else(|e| {
        eprintln!("{}: {e}", path.display());
        std::process::exit(1);
    });
    let Some(first) = frames.first() else {
        println!("empty recording");
        return;
    };
    let t0 = first.t;
    let mut gestures = Gestures::default();
    let mut fits = 0;
    println!(
        "t(s)   mode     | hand  raw/pose        size  rate/s | actions (replayed / recorded)"
    );
    for frame in &frames {
        let actions = gestures.update(&frame.hands(), frame.aspect, frame.t);
        let names: Vec<&str> = actions.iter().map(|a| a.name()).collect();
        if std::env::var_os("REPLAY_VALUES").is_some() {
            for a in &actions {
                println!("    {:6.2} {a:?}", frame.t - t0);
            }
        }
        fits += names.iter().filter(|n| **n == "fit").count();
        let mut cells = Vec::new();
        let mut interesting = !names.is_empty() || !frame.actions.is_empty();
        for side in [Side::Left, Side::Right] {
            let probe = gestures.probe(side);
            if let Some(p) = probe {
                interesting |= p.pose == Some(Pose::Open);
                cells.push(format!(
                    "{:5} {:>7}/{:<8} {:5.3} {:+6.2}",
                    side.name(),
                    p.raw.name(),
                    p.pose.map_or("-", |p| p.name()),
                    p.size,
                    p.size_rate,
                ));
            }
        }
        if all || interesting {
            println!(
                "{:6.2} {:8} | {} | {:?} / {:?}",
                frame.t - t0,
                gestures.mode(),
                cells.join(" | "),
                names,
                frame.actions
            );
        }
    }
    println!(
        "{} frames over {:.1} s, {fits} fit(s)",
        frames.len(),
        frames.last().map_or(0.0, |f| f.t - t0)
    );
}
