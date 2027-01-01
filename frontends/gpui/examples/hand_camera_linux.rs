//! Small command-line V4L2 probe: lists Linux cameras and grabs 30 frames
//! without saving pictures.
//!
//! Run on Linux:
//! `cargo run -p graffitty-gpui --example hand_camera_linux -- [DEVICE_ID]`

#[cfg(target_os = "linux")]
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex};
#[cfg(target_os = "linux")]
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Device {
    pub(crate) id: String,
    pub(crate) name: String,
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum State {
    Loading,
    WaitingPermission,
    Running,
    Denied,
    NoCamera,
    Failed,
}

struct Status {
    frames: usize,
    last_dims: (usize, usize),
    error: Option<(State, String)>,
}

pub(crate) struct Shared {
    stop: AtomicBool,
    status: Mutex<Status>,
    ready: Condvar,
}

#[allow(dead_code)]
impl Shared {
    fn new() -> Self {
        Self {
            stop: AtomicBool::new(false),
            status: Mutex::new(Status {
                frames: 0,
                last_dims: (0, 0),
                error: None,
            }),
            ready: Condvar::new(),
        }
    }

    fn done(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    fn fail(&self, state: State, error: String) {
        let mut s = self.status.lock().unwrap();
        if s.error.is_none() {
            s.error = Some((state, error));
        }
        self.stop.store(true, Ordering::SeqCst);
        self.ready.notify_all();
    }

    fn native_state(&self, code: i32) {
        match code {
            2 => self.fail(State::Denied, "Camera access is off.".into()),
            3 => self.fail(State::NoCamera, "No camera found.".into()),
            6 => self.fail(State::Failed, "The camera was disconnected.".into()),
            7 => self.fail(State::Failed, "Another app is using the camera.".into()),
            _ => self.fail(State::Failed, "The camera could not start.".into()),
        }
    }

    fn store_frame(&self, bgra: &[u8], width: usize, height: usize, stride: usize) -> bool {
        if width == 0 || height == 0 || stride < width * 4 || bgra.len() < stride * height {
            return false;
        }
        let mut s = self.status.lock().unwrap();
        s.frames += 1;
        s.last_dims = (width, height);
        self.ready.notify_all();
        true
    }
}

#[path = "../src/hand_camera_linux.rs"]
mod platform;

fn main() {
    #[cfg(not(target_os = "linux"))]
    {
        eprintln!("This V4L2 camera probe runs on Linux only.");
        std::process::exit(1);
    }

    #[cfg(target_os = "linux")]
    {
        const TARGET_FRAMES: usize = 30;
        let requested = std::env::args().nth(1);
        let devices = platform::devices();
        println!("Found {} camera(s):", devices.len());
        for (i, d) in devices.iter().enumerate() {
            println!("  [{i}] {}  (id: {})", d.name, d.id);
        }

        let shared = Arc::new(Shared::new());
        let Some(handle): Option<platform::Handle> = platform::open(&shared, requested.as_deref())
        else {
            let err = shared.status.lock().unwrap().error.clone();
            match err {
                Some((state, msg)) => eprintln!("Failed to open camera ({state:?}): {msg}"),
                None => eprintln!("Failed to open camera."),
            }
            std::process::exit(1);
        };

        let start = Instant::now();
        let deadline = start + Duration::from_secs(15);
        let result = {
            let mut status = shared.status.lock().unwrap();
            while status.frames < TARGET_FRAMES && status.error.is_none() {
                let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                    break;
                };
                let (next, _) = shared.ready.wait_timeout(status, rem).unwrap();
                status = next;
            }
            (status.frames, status.last_dims, status.error.clone())
        };
        shared.stop.store(true, Ordering::SeqCst);
        platform::close(handle);

        let elapsed = start.elapsed().as_secs_f64();
        match result {
            (n, (w, h), None) if n >= TARGET_FRAMES => {
                println!(
                    "Grabbed {n} frames ({w}x{h} BGRA) in {elapsed:.2}s ({:.1} fps).",
                    n as f64 / elapsed
                );
            }
            (n, _, Some((state, msg))) => {
                eprintln!("Camera stopped after {n} frame(s) ({state:?}): {msg}");
                std::process::exit(1);
            }
            (n, _, None) => {
                eprintln!("Timed out after {n}/{TARGET_FRAMES} frame(s) in {elapsed:.2}s.");
                std::process::exit(1);
            }
        }
    }
}
