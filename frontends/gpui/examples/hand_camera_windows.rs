//! Windows camera smoke test. No tracker, preview, recording or network.
#[cfg(windows)]
#[path = "../src/hand_camera_windows.rs"]
mod camera;

#[cfg(windows)]
use std::{
    sync::{Arc, mpsc},
    time::Duration,
};

#[cfg(windows)]
struct Device {
    id: String,
    name: String,
}
#[cfg(windows)]
enum State {
    Failed,
}
#[cfg(windows)]
struct Shared(mpsc::Sender<Result<(usize, usize), String>>);

#[cfg(windows)]
impl Shared {
    fn done(&self) -> bool {
        false
    }
    fn native_state(&self, code: i32) {
        let reason = match code {
            2 => "Camera access denied",
            3 => "No camera",
            6 => "Camera disconnected",
            7 => "Camera busy",
            _ => "Camera failed",
        };
        self.fail(State::Failed, reason.into());
    }
    fn fail(&self, _: State, reason: String) {
        let _ = self.0.send(Err(reason));
    }
    fn store_frame(&self, bgra: &[u8], width: usize, height: usize, stride: usize) -> bool {
        stride == width * 4
            && bgra.len() == stride * height
            && self.0.send(Ok((width, height))).is_ok()
    }
}

#[cfg(windows)]
fn main() -> Result<(), String> {
    let devices = camera::devices();
    for (i, d) in devices.iter().enumerate() {
        println!("{i}  {}", d.name);
    }
    let arg = std::env::args().nth(1);
    let id = match arg.as_deref() {
        Some("--list") => {
            return if devices.is_empty() {
                Err("No cameras found".into())
            } else {
                Ok(())
            };
        }
        Some(index) => Some(
            devices
                .get(
                    index
                        .parse::<usize>()
                        .map_err(|_| "Expected --list or index")?,
                )
                .ok_or("Invalid index")?
                .id
                .as_str(),
        ),
        None => None,
    };
    let (tx, rx) = mpsc::channel();
    let shared = Arc::new(Shared(tx));
    let handle = camera::open(&shared, id).ok_or("Could not start capture")?;
    let result = (0..30).try_fold((0, 0), |_, _| {
        rx.recv_timeout(Duration::from_secs(15))
            .map_err(|e| e.to_string())?
    });
    camera::close(handle);
    let (w, h) = result?;
    println!("30 BGRA frames, {w}x{h}");
    Ok(())
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Requires Windows");
}
