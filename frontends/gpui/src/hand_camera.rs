//! Hand Gestures' camera: webcam frames in, tracked hands out.
//!
//! [`Camera::start`] spawns a worker that loads the downloaded hand model,
//! checks it against its installed model.json, and opens the camera the
//! user chose, or the automatic choice. Frames arrive on the platform's
//! capture thread; the worker tracks the newest one and drops the rest.
//! Every tracked frame waits in a short queue with its capture time, and
//! [`Camera::poll`] hands them all to the UI thread in order, so the gesture
//! recogniser sees every one. Dropping the camera stops capture.
//!
//! Each desktop system has one `platform` module with the same three
//! functions and a `Handle`:
//!
//! - `devices() -> Vec<Device>`: the cameras, the automatic choice first.
//!   It may block, so it never runs on the UI thread, and it never asks
//!   for camera access.
//! - `open(&Arc<Shared>, Option<&str>) -> Option<Handle>`: starts capture
//!   from that device id; `None`, or an id that is gone, means the automatic
//!   choice. Frames go to [`Shared::store_frame`]; a failure goes to
//!   [`Shared::fail`] (or [`Shared::native_state`]), at once or later.
//! - `close(Handle)`: returns once no callback can run.
//!
//! Phones and tablets have no such module (`cfg(hand_camera)`, set in
//! build.rs): there `start` fails.
#![cfg_attr(not(hand_camera), allow(dead_code))]

use graffitty_hand_tracking::Hand;
use graffitty_hand_tracking::model::Store;
#[cfg(hand_camera)]
use graffitty_hand_tracking::{Frame, HandTracker};
use std::sync::atomic::{AtomicBool, Ordering};
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use std::time::Instant;

#[cfg(target_os = "macos")]
#[path = "hand_camera_macos.rs"]
mod platform;
#[cfg(target_os = "windows")]
#[path = "hand_camera_windows.rs"]
mod platform;
#[cfg(target_os = "linux")]
#[path = "hand_camera_linux.rs"]
mod platform;

/// A camera the user can choose. `id` is stable across restarts; `name` is the system's own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Device {
    pub(crate) id: String,
    pub(crate) name: String,
}

/// The connected cameras, the automatic choice first. It may block: never
/// call it on the UI thread. It never asks for camera access.
pub(crate) fn devices() -> Vec<Device> {
    #[cfg(hand_camera)]
    return platform::devices();
    #[cfg(not(hand_camera))]
    Vec::new()
}

/// The preview's widest frame, in pixels.
const PREVIEW_WIDTH: usize = 384;

/// Tracked frames kept for the UI: about half a second at 30 fps. A UI that
/// falls further behind loses the oldest first.
const TRACKED_QUEUE: usize = 16;

/// Why a camera that was unplugged while in use ended (state code 6). The
/// panel switches to another camera, or shows these words translated.
pub(crate) const DISCONNECTED: &str = "The camera was disconnected.";

/// Why a camera another app holds could not open (state code 7). Shown
/// translated.
pub(crate) const BUSY: &str = "Another app is using the camera.";

/// One tracked frame: its hands, width / height, and when it was captured.
#[derive(Clone, Debug)]
pub(crate) struct Tracked {
    pub(crate) hands: Vec<Hand>,
    pub(crate) aspect: f32,
    pub(crate) at: Instant,
}

/// Where the camera is. The last three are final: drop the camera.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum State {
    /// Loading the hand models and opening the camera.
    Loading,
    /// macOS is asking the user for camera access.
    WaitingPermission,
    /// Frames are being tracked.
    Running,
    /// Camera access is denied or restricted.
    Denied,
    /// No camera is connected.
    NoCamera,
    /// The models or the camera session failed. A frame that fails to
    /// track is skipped, never final.
    Failed,
}

impl State {
    fn is_final(self) -> bool {
        matches!(self, State::Denied | State::NoCamera | State::Failed)
    }
}

/// The newest camera frame, mirrored RGB8.
#[derive(Default)]
struct Captured {
    width: usize,
    height: usize,
    rgb: Vec<u8>,
    fresh: bool,
    /// When the camera delivered it.
    at: Option<Instant>,
}

struct Report {
    state: State,
    /// Set with a final state; every later poll returns it.
    error: Option<String>,
    /// Frames tracked since the last poll, oldest first, at most
    /// [`TRACKED_QUEUE`].
    frames: VecDeque<Tracked>,
    /// Why the newest frames could not be tracked, until one is again. Not
    /// final: the next frame tries again.
    tracking_error: Option<String>,
}

struct Shared {
    /// The camera was dropped.
    stop: AtomicBool,
    /// A final state ended the worker.
    ended: AtomicBool,
    frame: Mutex<Captured>,
    ready: Condvar,
    report: Mutex<Report>,
    /// The platform's camera, once the worker opened it. Lock order:
    /// `camera`, then `frame`, then `report`.
    #[cfg(hand_camera)]
    camera: Mutex<Option<platform::Handle>>,
    #[cfg(not(hand_camera))]
    camera: Mutex<Option<()>>,
    /// The newest frame as the panel shows it ([`Camera::preview`]). Its own
    /// lock, never held with another.
    preview: Mutex<Option<Arc<gpui::RenderImage>>>,
}

/// A poisoned lock still guards plain data; the camera callbacks must not panic.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    fn new() -> Self {
        Self {
            stop: AtomicBool::new(false),
            ended: AtomicBool::new(false),
            frame: Mutex::default(),
            ready: Condvar::new(),
            report: Mutex::new(Report { state: State::Loading, error: None, frames: VecDeque::new(), tracking_error: None }),
            camera: Mutex::new(None),
            preview: Mutex::new(None),
        }
    }

    fn done(&self) -> bool {
        self.stop.load(Ordering::SeqCst) || self.ended.load(Ordering::SeqCst)
    }

    /// Ends tracking with a final `state`. The worker wakes and exits.
    fn fail(&self, state: State, error: String) {
        debug_assert!(state.is_final());
        {
            let mut report = lock(&self.report);
            if report.error.is_none() {
                report.state = state;
                report.error = Some(error);
                report.frames.clear();
            }
        }
        // Set under the frame lock, so a worker about to wait sees it.
        {
            let _frame = lock(&self.frame);
            self.ended.store(true, Ordering::SeqCst);
        }
        self.ready.notify_all();
    }

    /// The platforms' state codes, the same on every system: 1 waiting for
    /// access, 2 denied, 3 no camera, 4 failed, 5 no usage description
    /// (macOS), 6 unplugged, 7 in use by another app. All but 1 are final.
    fn native_state(&self, code: i32) {
        match code {
            1 => {
                let mut report = lock(&self.report);
                if report.state == State::Loading {
                    report.state = State::WaitingPermission;
                }
            }
            // The panel shows each system's own way to allow it.
            2 => self.fail(State::Denied, "Camera access is off for Graffitty.".into()),
            3 => self.fail(State::NoCamera, "No camera found.".into()),
            5 => self.fail(
                State::Failed,
                "This build cannot ask for camera access: its Info.plist has no NSCameraUsageDescription.".into(),
            ),
            6 => self.fail(State::Failed, DISCONNECTED.into()),
            7 => self.fail(State::Failed, BUSY.into()),
            _ => self.fail(State::Failed, "The camera could not start.".into()),
        }
    }

    /// One frame's tracking result. A failed frame skips that frame only:
    /// the camera keeps running and the next frame tries again. Hands from
    /// the last tracked frame stay unreported, so nothing acts on a frame
    /// that failed. The first failure of a run is logged once.
    fn tracked(&self, result: Result<Vec<Hand>, String>, aspect: f32, at: Instant) {
        let mut report = lock(&self.report);
        if report.state.is_final() {
            return;
        }
        match result {
            Ok(hands) => {
                report.state = State::Running;
                if report.frames.len() == TRACKED_QUEUE {
                    report.frames.pop_front();
                }
                report.frames.push_back(Tracked { hands, aspect, at });
                report.tracking_error = None;
            }
            Err(error) => {
                if report.tracking_error.is_none() {
                    eprintln!("Hand tracking skipped a frame: {error}");
                }
                report.tracking_error = Some(error);
            }
        }
    }

    /// Stores one camera frame for the worker. False for a malformed buffer.
    fn store_frame(&self, bgra: &[u8], width: usize, height: usize, stride: usize) -> bool {
        let mut frame = lock(&self.frame);
        if !mirror_bgra(bgra, width, height, stride, &mut frame.rgb) {
            return false;
        }
        frame.width = width;
        frame.height = height;
        frame.fresh = true;
        frame.at = Some(Instant::now());
        drop(frame);
        self.ready.notify_one();
        self.store_preview(bgra, width, height, stride);
        true
    }

    /// Replaces the preview with this frame, already checked by `mirror_bgra`.
    fn store_preview(&self, bgra: &[u8], width: usize, height: usize, stride: usize) {
        let (pixels, w, h) = preview_bgra(bgra, width, height, stride);
        let Some(raster) = image::RgbaImage::from_raw(w as u32, h as u32, pixels) else { return };
        let image = Arc::new(gpui::RenderImage::new(vec![image::Frame::new(raster)]));
        *lock(&self.preview) = Some(image);
    }
}

/// A mirrored copy of a checked BGRA frame at most [`PREVIEW_WIDTH`] wide,
/// nearest pixel, aspect kept: BGRA8 rows (GPUI's image order), opaque.
fn preview_bgra(source: &[u8], width: usize, height: usize, stride: usize) -> (Vec<u8>, usize, usize) {
    let w = PREVIEW_WIDTH.min(width);
    let h = (height * w / width).max(1);
    let mut out = vec![0; w * h * 4];
    for (y, row) in out.chunks_exact_mut(w * 4).enumerate() {
        let source_row = &source[y * height / h * stride..];
        for (x, pixel) in row.chunks_exact_mut(4).enumerate() {
            let sx = width - 1 - x * width / w;
            pixel.copy_from_slice(&source_row[sx * 4..][..4]);
            pixel[3] = 255;
        }
    }
    (out, w, h)
}

/// BGRA rows (`stride` bytes apart) to mirrored RGB8, so the preview and the
/// gestures read like a mirror. False, leaving `rgb` alone, when the buffer
/// is too short for its size.
fn mirror_bgra(source: &[u8], width: usize, height: usize, stride: usize, rgb: &mut Vec<u8>) -> bool {
    let Some(row_bytes) = width.checked_mul(4) else { return false };
    if width == 0 || height == 0 || stride < row_bytes {
        return false;
    }
    let needed = stride.checked_mul(height - 1).and_then(|n| n.checked_add(row_bytes));
    if needed.is_none_or(|n| source.len() < n) {
        return false;
    }
    rgb.resize(width * height * 3, 0);
    for y in 0..height {
        let row = &source[y * stride..][..row_bytes];
        let out = &mut rgb[y * width * 3..][..width * 3];
        for (x, pixel) in out.chunks_exact_mut(3).enumerate() {
            let p = &row[(width - 1 - x) * 4..][..4];
            pixel.copy_from_slice(&[p[2], p[1], p[0]]);
        }
    }
    true
}

/// Opens the camera unless it was already dropped. False after a failure,
/// which is then reported.
#[cfg(hand_camera)]
fn open_camera(shared: &Arc<Shared>, device: Option<&str>) -> bool {
    let mut camera = lock(&shared.camera);
    if shared.done() {
        return false;
    }
    match platform::open(shared, device) {
        Some(handle) => {
            *camera = Some(handle);
            true
        }
        None => {
            drop(camera);
            // Keeps the platform's own reason when it gave one.
            shared.fail(State::Failed, "The camera could not start.".into());
            false
        }
    }
}

/// Stops the camera. Returns once no callback can run any more.
fn close_camera(shared: &Arc<Shared>) {
    let Some(handle) = lock(&shared.camera).take() else { return };
    #[cfg(hand_camera)]
    platform::close(handle);
    #[cfg(not(hand_camera))]
    let () = handle;
}

/// Loads the models, opens the camera and tracks the newest frame until the
/// camera is dropped or fails. A frame that fails to track is skipped
/// ([`Shared::tracked`]); only the models, permission and camera end it.
#[cfg(hand_camera)]
fn work(shared: Arc<Shared>, store: Store, device: Option<String>) {
    let model = match store.load() {
        Ok(model) => model,
        Err(e) => return shared.fail(State::Failed, format!("Hand model: {e}")),
    };
    let mut tracker = match HandTracker::new(&model.palm, &model.landmark) {
        Ok(tracker) => tracker,
        Err(e) => return shared.fail(State::Failed, format!("Hand model: {e}")),
    };
    drop(model);
    if !open_camera(&shared, device.as_deref()) {
        return;
    }
    let mut current = Captured::default();
    loop {
        {
            let mut frame = lock(&shared.frame);
            while !frame.fresh && !shared.done() {
                frame = shared.ready.wait(frame).unwrap_or_else(PoisonError::into_inner);
            }
            if shared.done() {
                return;
            }
            std::mem::swap(&mut *frame, &mut current);
            frame.fresh = false;
        }
        let view = Frame { width: current.width, height: current.height, rgb: &current.rgb };
        let aspect = current.width as f32 / current.height as f32;
        let at = current.at.unwrap_or_else(Instant::now);
        shared.tracked(tracker.process(&view), aspect, at);
    }
}

/// The webcam and its hand tracker. Dropping it turns the camera off.
pub(crate) struct Camera {
    shared: Arc<Shared>,
}

impl Camera {
    /// Starts loading the installed model from `store` and opening the
    /// camera with id `device`, and returns at once. `None`, or an id that
    /// is gone, opens the automatic choice. The first start may ask the
    /// system for camera access ([`State::WaitingPermission`]).
    #[cfg_attr(not(hand_camera), allow(unused_variables))]
    pub(crate) fn start(store: Store, device: Option<String>) -> Result<Self, String> {
        #[cfg(hand_camera)]
        {
            let shared = Arc::new(Shared::new());
            let worker = shared.clone();
            std::thread::Builder::new()
                .name("hand-camera".into())
                .spawn(move || work(worker, store, device))
                .map_err(|e| format!("Hand camera thread: {e}"))?;
            Ok(Self { shared })
        }
        #[cfg(not(hand_camera))]
        Err("Hand gestures need a desktop camera.".into())
    }

    /// Every frame tracked since the last poll, oldest first; empty while
    /// loading, waiting for permission, or between frames.
    /// `Err` is final ([`Camera::state`] says why): drop the camera.
    pub(crate) fn poll(&mut self) -> Result<Vec<Tracked>, String> {
        let mut report = lock(&self.shared.report);
        if let Some(error) = &report.error {
            return Err(error.clone());
        }
        Ok(report.frames.drain(..).collect())
    }

    /// Where the camera is, for the panel's status line.
    pub(crate) fn state(&self) -> State {
        lock(&self.shared.report).state
    }

    /// The newest camera frame, mirrored and at most [`PREVIEW_WIDTH`]
    /// wide, until the next one replaces it; apart from [`Camera::poll`].
    /// Each frame is a new image: the painter drops the one it showed
    /// before from its atlas.
    pub(crate) fn preview(&self) -> Option<Arc<gpui::RenderImage>> {
        lock(&self.shared.preview).clone()
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        {
            // Under `camera`, so a worker still opening the camera sees it;
            // under `frame`, so a waiting worker wakes to it.
            let _camera = lock(&self.shared.camera);
            let _frame = lock(&self.shared.frame);
            self.shared.stop.store(true, Ordering::SeqCst);
        }
        self.shared.ready.notify_all();
        close_camera(&self.shared);
        // The worker exits on its own; a model load in flight finishes first.
    }
}

#[cfg(test)]
mod tests {
    use super::{Camera, PREVIEW_WIDTH, Shared, State, TRACKED_QUEUE, mirror_bgra, preview_bgra};
    use graffitty_hand_tracking::{Hand, Side};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    fn camera() -> Camera {
        Camera { shared: Arc::new(Shared::new()) }
    }

    fn hand(side: Side) -> Hand {
        Hand { side, points: [[0.5; 3]; 21], world: [[0.; 3]; 21], score: 0.9 }
    }

    #[test]
    fn frames_are_mirrored_to_rgb_and_skip_row_padding() {
        // Two pixels per row, one padding pixel, two rows.
        let bgra = [
            1, 2, 3, 255, 4, 5, 6, 255, 99, 99, 99, 99, //
            7, 8, 9, 255, 10, 11, 12, 255,
        ];
        let mut rgb = Vec::new();
        assert!(mirror_bgra(&bgra, 2, 2, 12, &mut rgb));
        assert_eq!(rgb, [6, 5, 4, 3, 2, 1, 12, 11, 10, 9, 8, 7]);
    }

    #[test]
    fn short_or_malformed_buffers_are_ignored() {
        let mut rgb = vec![42];
        assert!(!mirror_bgra(&[0; 8], 2, 1, 4, &mut rgb), "stride shorter than a row");
        assert!(!mirror_bgra(&[0; 15], 2, 2, 8, &mut rgb), "last row cut short");
        assert!(!mirror_bgra(&[], 0, 1, 0, &mut rgb), "empty frame");
        assert!(!mirror_bgra(&[0; 4], usize::MAX, 1, 4, &mut rgb), "overflowing width");
        assert_eq!(rgb, [42]);
        let shared = Shared::new();
        assert!(!shared.store_frame(&[0; 15], 2, 2, 8));
        assert!(!shared.frame.lock().unwrap().fresh);
        assert!(shared.frame.lock().unwrap().at.is_none());
        let before = Instant::now();
        assert!(shared.store_frame(&[0; 16], 2, 2, 8));
        assert!(shared.frame.lock().unwrap().at.is_some_and(|at| at >= before), "a stored frame keeps its capture time");
    }

    #[test]
    fn poll_returns_every_tracked_frame_once_in_capture_order() {
        let mut camera = camera();
        assert_eq!(camera.state(), State::Loading);
        assert!(camera.poll().unwrap().is_empty());
        camera.shared.native_state(1);
        assert_eq!(camera.state(), State::WaitingPermission);
        let start = Instant::now();
        let later = start + Duration::from_millis(33);
        camera.shared.tracked(Ok(vec![hand(Side::Left)]), 4. / 3., start);
        camera.shared.tracked(Ok(vec![hand(Side::Right), hand(Side::Left)]), 16. / 9., later);
        assert_eq!(camera.state(), State::Running);
        let frames = camera.poll().unwrap();
        assert_eq!(frames.iter().map(|f| (f.hands.len(), f.aspect, f.at)).collect::<Vec<_>>(), [(1, 4. / 3., start), (2, 16. / 9., later)]);
        assert_eq!(frames[1].hands.iter().map(|h| h.side).collect::<Vec<_>>(), [Side::Right, Side::Left]);
        assert!(camera.poll().unwrap().is_empty(), "the same frame is not reported twice");
        // A late permission callback does not undo a running camera.
        camera.shared.native_state(1);
        assert_eq!(camera.state(), State::Running);
    }

    #[test]
    fn a_ui_that_falls_behind_loses_the_oldest_frames_first() {
        let mut camera = camera();
        let start = Instant::now();
        let at = |i: usize| start + Duration::from_millis(i as u64);
        for i in 0..TRACKED_QUEUE + 3 {
            camera.shared.tracked(Ok(vec![hand(Side::Left)]), 1., at(i));
        }
        let frames = camera.poll().unwrap();
        assert_eq!(frames.len(), TRACKED_QUEUE);
        assert_eq!(frames.first().map(|f| f.at), Some(at(3)));
        assert_eq!(frames.last().map(|f| f.at), Some(at(TRACKED_QUEUE + 2)));
    }

    #[test]
    fn a_final_state_is_reported_on_every_poll_and_ends_the_worker() {
        for (code, state) in [(2, State::Denied), (3, State::NoCamera), (4, State::Failed), (5, State::Failed), (6, State::Failed), (7, State::Failed)] {
            let mut camera = camera();
            camera.shared.tracked(Ok(vec![hand(Side::Left)]), 1., Instant::now());
            camera.shared.native_state(code);
            assert!(camera.shared.report.lock().unwrap().frames.is_empty(), "queued frames are dropped");
            assert_eq!(camera.state(), state, "code {code}");
            assert!(camera.shared.done(), "the worker stops waiting for frames");
            let first = camera.poll().unwrap_err();
            assert_eq!(camera.poll().unwrap_err(), first, "the error stays");
            // A later failure keeps the first reason.
            camera.shared.native_state(4);
            assert_eq!(camera.state(), state);
            assert_eq!(camera.poll().unwrap_err(), first);
        }
        let mut camera = camera();
        camera.shared.native_state(5);
        assert!(camera.poll().unwrap_err().contains("NSCameraUsageDescription"));
    }

    /// A frame the tracker failed on is skipped. One
    /// bad frame must not turn Hand Gestures' camera off.
    #[test]
    fn a_frame_that_fails_to_track_is_skipped_and_the_next_one_recovers() {
        let mut camera = camera();
        let now = Instant::now();
        camera.shared.tracked(Ok(vec![hand(Side::Left)]), 1., now);
        assert_eq!(camera.poll().unwrap().len(), 1);
        camera.shared.tracked(Err("palm: bad tensor".into()), 1., now);
        camera.shared.tracked(Err("palm: bad tensor".into()), 1., now);
        assert_eq!(camera.state(), State::Running, "still running");
        assert!(!camera.shared.done(), "the worker keeps waiting for frames");
        assert!(camera.poll().unwrap().is_empty(), "a failed frame reports no hands");
        assert!(camera.shared.report.lock().unwrap().tracking_error.is_some());
        camera.shared.tracked(Ok(vec![hand(Side::Right)]), 4. / 3., now);
        let frames = camera.poll().unwrap();
        assert_eq!((frames[0].hands[0].side, frames[0].aspect), (Side::Right, 4. / 3.));
        assert!(camera.shared.report.lock().unwrap().tracking_error.is_none(), "recovered");
    }

    /// A tracking result never revives a camera that ended, nor does a
    /// failed frame before the first success leave the loading state early.
    #[test]
    fn tracking_results_never_override_a_final_state() {
        let mut camera = camera();
        let now = Instant::now();
        camera.shared.tracked(Err("first frame".into()), 1., now);
        assert_eq!(camera.state(), State::Loading);
        assert!(camera.poll().unwrap().is_empty());
        camera.shared.native_state(2);
        camera.shared.tracked(Ok(vec![hand(Side::Left)]), 1., now);
        camera.shared.tracked(Err("late".into()), 1., now);
        assert_eq!(camera.state(), State::Denied);
        assert!(camera.poll().unwrap_err().contains("Camera access is off"));
    }

    #[test]
    fn dropping_a_camera_that_never_opened_only_stops_the_worker() {
        let camera = camera();
        let shared = camera.shared.clone();
        drop(camera);
        assert!(shared.done());
        assert!(shared.camera.lock().unwrap().is_none());
        assert_eq!(Arc::strong_count(&shared), 1);
    }

    #[cfg(not(hand_camera))]
    #[test]
    fn phones_report_that_the_camera_needs_a_desktop() {
        let dir = tempfile::tempdir().unwrap();
        let store = graffitty_hand_tracking::model::Store::new(dir.path().join("models"));
        assert!(Camera::start(store, None).is_err());
        assert!(super::devices().is_empty());
    }

    #[test]
    fn an_unplugged_camera_ends_with_the_shared_reason() {
        let mut camera = camera();
        camera.shared.native_state(6);
        assert_eq!(camera.state(), State::Failed);
        assert_eq!(camera.poll().unwrap_err(), super::DISCONNECTED);
        let mut camera = self::camera();
        camera.shared.native_state(7);
        assert_eq!(camera.poll().unwrap_err(), super::BUSY);
    }

    /// As the gestures read it: a mirror, so the left of the frame is the
    /// camera's right. Row padding is skipped and every pixel is opaque.
    #[test]
    fn the_preview_is_a_mirrored_opaque_copy_in_gpui_byte_order() {
        let bgra = [
            1, 2, 3, 0, 4, 5, 6, 7, 99, 99, 99, 99, //
            8, 9, 10, 11, 12, 13, 14, 15,
        ];
        let (pixels, w, h) = preview_bgra(&bgra, 2, 2, 12);
        assert_eq!((w, h), (2, 2), "a small frame keeps its size");
        assert_eq!(pixels, [4, 5, 6, 255, 1, 2, 3, 255, 12, 13, 14, 255, 8, 9, 10, 255]);
    }

    #[test]
    fn a_wide_frame_shrinks_to_the_preview_width_keeping_its_aspect() {
        let (width, height) = (1280, 720);
        let mut bgra = vec![0; width * height * 4];
        // The camera's top-right pixel: the preview's top-left, mirrored.
        bgra[(width - 1) * 4..][..4].copy_from_slice(&[10, 20, 30, 40]);
        let (pixels, w, h) = preview_bgra(&bgra, width, height, width * 4);
        assert_eq!((w, h), (PREVIEW_WIDTH, 216));
        assert_eq!(pixels.len(), w * h * 4);
        assert_eq!(pixels[..4], [10, 20, 30, 255]);
        assert!(pixels.chunks_exact(4).all(|p| p[3] == 255));
        // A one-row sliver never rounds to an empty image.
        assert_eq!(preview_bgra(&[0; 4000 * 4], 4000, 1, 4000 * 4).2, 1);
    }

    /// The preview has its own slot: polling hands leaves it, and each
    /// accepted frame replaces it with a new image. A malformed one does not.
    #[test]
    fn the_newest_frame_is_the_preview_until_another_arrives() {
        let mut camera = camera();
        assert!(camera.preview().is_none(), "no frame yet");
        assert!(camera.shared.store_frame(&[1, 2, 3, 4, 5, 6, 7, 8], 2, 1, 8));
        let first = camera.preview().expect("a stored frame is the preview");
        assert_eq!(first.size(0), gpui::size(gpui::DevicePixels(2), gpui::DevicePixels(1)));
        assert_eq!(first.as_bytes(0).unwrap(), [5, 6, 7, 255, 1, 2, 3, 255]);
        let _ = camera.poll();
        assert!(camera.preview().is_some_and(|p| Arc::ptr_eq(&p, &first)), "polling hands keeps it");
        assert!(!camera.shared.store_frame(&[0; 3], 2, 1, 8));
        assert!(camera.preview().is_some_and(|p| Arc::ptr_eq(&p, &first)), "a bad buffer keeps the last frame");
        assert!(camera.shared.store_frame(&[9; 8], 2, 1, 8));
        let second = camera.preview().unwrap();
        assert!(!Arc::ptr_eq(&second, &first) && second.id != first.id, "a new frame is a new image");
    }
}
