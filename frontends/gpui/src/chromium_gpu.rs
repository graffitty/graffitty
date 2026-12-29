//! Local Chromium GPU frame import:
//! - macOS: verify peer PID and import IOSurfaces on the window's Metal device (`mach-iosurface-v1`).
//! - Windows: verify peer PID and import NT-shared D3D11 textures (`d3d-shared-nt-v1`).
use super::*;
#[cfg(any(target_os = "windows", test))]
use crate::browser::clip_to_pane;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

#[cfg(native_metal)]
use core_foundation::base::TCFType;
#[cfg(native_metal)]
use core_video::pixel_buffer::{CVPixelBuffer, CVPixelBufferRef};
#[cfg(target_os = "macos")]
use graffitty_chromium_video::shared_gpu::Receiver;
#[cfg(target_os = "macos")]
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
#[cfg(target_os = "macos")]
use std::ffi::c_void;

#[cfg(target_os = "windows")]
use graffitty_chromium_video::shared_gpu::{D3d11Received, D3d11Receiver, d3d11_hardware_luid};
#[cfg(target_os = "windows")]
use std::sync::atomic::AtomicU64;

/// RemoteChromiumSession: retry `chromium_gpu_confirm` for up to 4.5 s while
/// the server confirms the GPU proof.
const CONFIRM_WINDOW: Duration = Duration::from_millis(4500);
const CONFIRM_RETRY: Duration = Duration::from_millis(80);

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn gft_surface_renderer(view: *mut c_void) -> *mut c_void;
    fn gft_surface_device(renderer: *mut c_void) -> *mut c_void;
    fn gft_surface_renderer_release(renderer: *mut c_void);
    #[cfg(native_metal)]
    fn gft_surface_picture(renderer: *mut c_void, texture: *mut c_void) -> CVPixelBufferRef;
}

#[cfg(target_os = "macos")]
struct Renderer(*mut c_void);
// The worker uses only immutable Metal resources and the thread-safe CIContext.
// The NSView is inspected on the main thread and never retained by the worker.
#[cfg(target_os = "macos")]
unsafe impl Send for Renderer {}
#[cfg(target_os = "macos")]
unsafe impl Sync for Renderer {}
#[cfg(target_os = "macos")]
impl Drop for Renderer {
    fn drop(&mut self) {
        unsafe { gft_surface_renderer_release(self.0) }
    }
}

#[cfg(native_metal)]
type FrameData = CVPixelBuffer;

#[cfg(all(target_os = "macos", not(native_metal)))]
mod iosurface;
#[cfg(all(target_os = "macos", not(native_metal)))]
use iosurface::FrameData;

#[cfg(native_metal)]
fn paint_frame(frame: &FrameData, bounds: Bounds<Pixels>, clip: (Bounds<Pixels>, Pixels), win: &mut Window) -> bool {
    win.paint_rounded_surface(bounds, crate::objc2_bridge::pixel_buffer(frame), clip.0, gpui::Corners::all(clip.1));
    true
}
#[cfg(all(target_os = "macos", not(native_metal)))]
use iosurface::paint_frame;

#[cfg(target_os = "windows")]
#[derive(Clone)]
struct FrameData {
    image: Arc<gpui::RenderImage>,
    width: f32,
    height: f32,
}

/// Captured snapshot of a pane's active GPU surface for Push/Pull tab
/// transition rendering, independent of live stream updates.
#[allow(dead_code)]
#[derive(Clone)]
pub struct SurfaceSnapshot {
    frame: FrameData,
}

#[allow(dead_code)]
impl SurfaceSnapshot {
    pub fn size(&self) -> (f32, f32) {
        #[cfg(target_os = "macos")]
        {
            (
                (self.frame.get_width() as f32).max(1.),
                (self.frame.get_height() as f32).max(1.),
            )
        }
        #[cfg(target_os = "windows")]
        {
            (self.frame.width.max(1.), self.frame.height.max(1.))
        }
    }

    pub fn element(&self, clip: (Bounds<Pixels>, Pixels)) -> (f32, f32, AnyElement) {
        let (w, h) = self.size();
        #[cfg(target_os = "macos")]
        {
            let frame = self.frame.clone();
            (
                w,
                h,
                canvas(
                    |_, _, _| (),
                    move |bounds, _, win, _| {
                        paint_frame(&frame, bounds, clip, win);
                    },
                )
                .size_full()
                .into_any_element(),
            )
        }
        #[cfg(target_os = "windows")]
        {
            let image = self.frame.image.clone();
            (
                w,
                h,
                canvas(
                    |_, _, _| (),
                    move |bounds, _, win, _| {
                        let (visible, corners) = clip_to_pane(bounds, clip);
                        let _ = win.paint_image(visible, bounds, corners, image.clone(), 0, false);
                    },
                )
                .size_full()
                .into_any_element(),
            )
        }
    }
}

#[derive(Default)]
struct Mail {
    proof: bool,
    frame: Option<(u64, FrameData)>,
    failed: bool,
}
// Once produced, the only accessor across the mailbox is an immutable reader.
unsafe impl Send for Mail {}

/// Rejects a stream generation whose frame could not be painted, so the server
/// resumes encoded previews instead of leaving the pane blank. On Windows,
/// `paint_image` fails when the atlas cannot hold the page (larger than the
/// renderer's maximum texture size, or out of memory).
#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
fn reject_unpainted(painted: bool, mail: &Mutex<Mail>, wake: &async_channel::Sender<()>) {
    if !painted {
        mail.lock().unwrap().failed = true;
        let _ = wake.try_send(());
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PendingKind {
    Offer,
    Confirm,
    Reject,
}

#[allow(dead_code)]
fn cancel_pending_tickets<T>(
    pending: &mut Vec<(u64, u64, PendingKind, T)>,
    mut cancel: impl FnMut(u64),
) {
    for (ticket, _, _, _) in pending.drain(..) {
        cancel(ticket);
    }
}

/// How long a pane waits after its stream stopped before offering GPU sharing again.
const OFFER_RETRY: Duration = Duration::from_secs(5);

struct Stream {
    #[cfg(target_os = "macos")]
    waiter: Option<Arc<graffitty_chromium_video::surface::SurfaceWait>>,
    mail: Arc<Mutex<Mail>>,
    stop: Arc<AtomicBool>,
    frame: Option<(u64, FrameData)>,
    #[cfg(target_os = "macos")]
    painted: Rc<std::cell::Cell<Option<(u64, Bounds<Pixels>)>>>,
    active: bool,
    rejected: bool,
    confirm_deadline: Option<Instant>,
    confirm_retry_at: Option<Instant>,
}

impl Stream {
    fn stop(&self) {
        self.stop.store(true, Ordering::Release);
        #[cfg(target_os = "macos")]
        if let Some(w) = &self.waiter { w.signal(); }
    }
}
impl Drop for Stream {
    fn drop(&mut self) {
        self.stop();
    }
}

pub struct Gpu {
    #[cfg(target_os = "macos")]
    renderer: Option<Arc<Renderer>>,
    #[cfg(target_os = "windows")]
    adapter_luid: Option<u64>,
    #[cfg(target_os = "windows")]
    retired: Vec<Arc<gpui::RenderImage>>,
    wake: async_channel::Sender<()>,
    streams: BTreeMap<u64, Stream>,
    pending: Vec<(u64, u64, PendingKind, std::sync::Weak<AtomicBool>)>,
    unavailable: std::collections::HashSet<u64>,
    activated: Vec<u64>,
    /// The last frame of a stream the server stopped, shown until another picture arrives.
    held: BTreeMap<u64, FrameData>,
    /// When a pane whose stream stopped may offer GPU sharing again.
    offer_after: BTreeMap<u64, Instant>,
}

/// How many pictures were imported, for test scripts.
#[cfg(all(windows, feature = "e2e"))]
pub static IMPORTED: AtomicU64 = AtomicU64::new(0);

impl Gpu {
    /// The latest imported frame's number, width and height, for test scripts.
    #[cfg(all(windows, feature = "e2e"))]
    pub fn imported(&self, id: u64) -> Option<(u64, f32, f32)> {
        self.streams.get(&id)?.frame.as_ref().map(|(sequence, frame)| (*sequence, frame.width, frame.height))
    }

    pub fn has_frame(&self, id: u64) -> bool {
        self.frame(id).is_some()
    }

    /// The frame to show: the stream's, or the last one of a stream that stopped.
    fn frame(&self, id: u64) -> Option<&FrameData> {
        self.streams
            .get(&id)
            .and_then(|stream| stream.frame.as_ref().map(|(_, frame)| frame))
            .or_else(|| self.held.get(&id))
    }

    /// Drops a stopped stream's last frame once another picture replaces it.
    pub fn release_held(&mut self, id: u64) {
        if let Some(_frame) = self.held.remove(&id) {
            #[cfg(target_os = "windows")]
            self.retired.push(_frame.image);
        }
    }

    fn release_all_held(&mut self) {
        for id in self.held.keys().copied().collect::<Vec<_>>() {
            self.release_held(id);
        }
    }

    pub fn is_active(&self, id: u64) -> bool {
        self.streams.get(&id).is_some_and(|stream| stream.active && !stream.rejected)
    }

    /// Returns Chromium pane IDs whose GPU sharing transitioned to active since
    /// the last call, so the caller can immediately release any hardware video
    /// decoder and flush pending flow acks.
    #[allow(dead_code)]
    pub fn take_activated(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.activated)
    }

    #[cfg(target_os = "windows")]
    pub fn adapter_luid(&self) -> Option<u64> {
        self.adapter_luid
    }

    #[cfg(target_os = "windows")]
    pub fn release_retired(&mut self, cx: &mut App) {
        if self.retired.is_empty() { return; }
        let images = std::mem::take(&mut self.retired);
        // An update can temporarily lease its window out of App.windows.
        cx.defer(move |cx| {
            for image in images { cx.drop_image(image, None); }
        });
    }

    pub fn new(window: &Window, wake: async_channel::Sender<()>) -> Self {
        #[cfg(target_os = "macos")]
        let renderer = HasWindowHandle::window_handle(window).ok().and_then(|h| {
            let RawWindowHandle::AppKit(raw) = h.as_raw() else {
                return None;
            };
            let ptr = unsafe { gft_surface_renderer(raw.ns_view.as_ptr()) };
            (!ptr.is_null()).then(|| Arc::new(Renderer(ptr)))
        });
        #[cfg(target_os = "windows")]
        let _ = window;
        #[cfg(target_os = "windows")]
        let adapter_luid = d3d11_hardware_luid();
        Self {
            #[cfg(target_os = "macos")]
            renderer,
            #[cfg(target_os = "windows")]
            adapter_luid,
            #[cfg(target_os = "windows")]
            retired: Vec::new(),
            wake,
            streams: Default::default(),
            pending: vec![],
            unavailable: Default::default(),
            activated: Vec::new(),
            held: Default::default(),
            offer_after: Default::default(),
        }
    }

    pub fn offer(
        &mut self,
        id: u64,
        client: &mut graffitty_client_core::client::Client,
    ) -> Result<()> {
        if self.streams.contains_key(&id)
            || self.unavailable.contains(&id)
            || self.offer_after.get(&id).is_some_and(|&at| Instant::now() < at)
        {
            return Ok(());
        }
        #[cfg(target_os = "macos")]
        {
            let (Some(renderer), Some(pid)) = (self.renderer.clone(), client.local_peer_pid()) else {
                return Ok(());
            };
            let Ok(mut receiver) = Receiver::new() else {
                self.unavailable.insert(id);
                return Ok(());
            };
            let waiter = graffitty_chromium_video::surface::SurfaceWait::new(receiver.port()).map(Arc::new);
            let endpoint = receiver.endpoint().to_owned();
            let stop = Arc::new(AtomicBool::new(false));
            let mail = Arc::new(Mutex::new(Mail::default()));
            let stream = Stream {
                mail: mail.clone(),
                stop: stop.clone(),
                frame: None,
                waiter: waiter.clone(),
                painted: Default::default(),
                active: false,
                rejected: false,
                confirm_deadline: None,
                confirm_retry_at: None,
            };
            let wake = self.wake.clone();
            let worker = std::thread::Builder::new()
                .name("GPUI Chromium surface".into())
                .spawn(move || {
                    let device = unsafe { gft_surface_device(renderer.0) };
                    let started = Instant::now();
                    let mut proved = false;
                    while !stop.load(Ordering::Acquire) {
                        if !proved && started.elapsed() > Duration::from_secs(10) {
                            mail.lock().unwrap().failed = true;
                            let _ = wake.try_send(());
                            break;
                        }
                        let result = receiver.receive(pid).and_then(|frame| {
                            let Some(mut frame) = frame else {
                                return Ok(false);
                            };
                            if frame.is_probe {
                                unsafe { frame.prove(device)? };
                                proved = true;
                                mail.lock().unwrap().proof = true;
                            } else {
                                #[cfg(native_metal)]
                                let image = {
                                    let texture = unsafe { frame.surface.metal_texture(device)? };
                                    let image = unsafe { gft_surface_picture(renderer.0, texture) };
                                    if image.is_null() {
                                        return Err("Cannot convert Chromium surface".into());
                                    }
                                    unsafe { CVPixelBuffer::wrap_under_create_rule(image) }
                                };
                                #[cfg(not(native_metal))]
                                let image = FrameData::new(frame.surface.clone());
                                mail.lock().unwrap().frame = Some((frame.sequence, image));
                            }
                            Ok(true)
                        });
                        match result {
                            Ok(false) => match &waiter {
                                Some(w) => w.wait((!proved).then(|| Duration::from_secs(10).saturating_sub(started.elapsed()))),
                                None => std::thread::sleep(Duration::from_millis(8)),
                            },
                            Ok(true) => {
                                let _ = wake.try_send(());
                            }
                            Err(_) => {
                                mail.lock().unwrap().failed = true;
                                let _ = wake.try_send(());
                                break;
                            }
                        }
                    }
                });
            if worker.is_err() {
                self.unavailable.insert(id);
                return Ok(());
            }
            let generation = Arc::downgrade(&stream.stop);
            self.streams.insert(id, stream);
            let request = client.request_async(json!({
                "type": "chromium_gpu_offer",
                "session": id,
                "mechanism": "mach-iosurface-v1",
                "endpoint": endpoint,
            }))?;
            self.pending.push((request, id, PendingKind::Offer, generation));
            Ok(())
        }
        #[cfg(target_os = "windows")]
        {
            static SERIAL: AtomicU64 = AtomicU64::new(1);
            let Some(pid) = client.local_peer_pid() else {
                return Ok(());
            };
            if self.adapter_luid.is_none() {
                return Ok(());
            }
            let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
            let endpoint = format!(r"\\.\pipe\graffitty-gpu-{}-{id}-{serial}", std::process::id());
            let Ok(mut receiver) = D3d11Receiver::new(&endpoint) else {
                self.unavailable.insert(id);
                return Ok(());
            };
            let luid = receiver.luid();
            self.adapter_luid = Some(luid);
            let stop = Arc::new(AtomicBool::new(false));
            let mail = Arc::new(Mutex::new(Mail::default()));
            let stream = Stream {
                mail: mail.clone(),
                stop: stop.clone(),
                frame: None,
                active: false,
                rejected: false,
                confirm_deadline: None,
                confirm_retry_at: None,
            };
            let wake = self.wake.clone();
            let worker = std::thread::Builder::new()
                .name("GPUI Chromium D3D11".into())
                .spawn(move || {
                    let started = Instant::now();
                    let mut proved = false;
                    while !stop.load(Ordering::Acquire) {
                        if !proved && started.elapsed() > Duration::from_secs(10) {
                            mail.lock().unwrap().failed = true;
                            let _ = wake.try_send(());
                            break;
                        }
                        match receiver.receive(pid) {
                            Ok(None) => std::thread::sleep(Duration::from_millis(8)),
                            Ok(Some(D3d11Received::Probe)) => {
                                proved = true;
                                mail.lock().unwrap().proof = true;
                                let _ = wake.try_send(());
                            }
                            Ok(Some(D3d11Received::Frame { bgra, width, height, sequence })) => {
                                if let Some(raster) = image::RgbaImage::from_raw(width, height, bgra) {
                                    #[cfg(feature = "e2e")]
                                    IMPORTED.fetch_add(1, Ordering::Relaxed);
                                    let render = Arc::new(gpui::RenderImage::new(vec![image::Frame::new(raster)]));
                                    mail.lock().unwrap().frame = Some((
                                        sequence,
                                        FrameData { image: render, width: width as f32, height: height as f32 },
                                    ));
                                    let _ = wake.try_send(());
                                }
                            }
                            Err(_) => {
                                mail.lock().unwrap().failed = true;
                                let _ = wake.try_send(());
                                break;
                            }
                        }
                    }
                });
            if worker.is_err() {
                self.unavailable.insert(id);
                return Ok(());
            }
            let generation = Arc::downgrade(&stream.stop);
            self.streams.insert(id, stream);
            let request = client.request_async(json!({
                "type": "chromium_gpu_offer",
                "session": id,
                "mechanism": "d3d-shared-nt-v1",
                "endpoint": endpoint,
                "adapter_luid": luid,
            }))?;
            self.pending.push((request, id, PendingKind::Offer, generation));
            Ok(())
        }
    }

    fn clear_streams(&mut self) {
        self.release_all_held();
        self.offer_after.clear();
        #[cfg(target_os = "windows")]
        for (_, s) in std::mem::take(&mut self.streams) {
            if let Some((_, frame)) = &s.frame {
                self.retired.push(frame.image.clone());
            }
        }
        #[cfg(not(target_os = "windows"))]
        self.streams.clear();
    }

    /// Drop every stream offered to a lost server; a reconnected one knows none.
    pub fn forget_server(&mut self) {
        self.clear_streams();
        self.pending.clear();
        self.unavailable.clear();
        self.activated.clear();
    }

    /// Drop every stream owned by the outgoing session on a still-live `client`,
    /// cancelling in-flight GPU handshake tickets so `Client::pending`/`replies`
    /// never leak across `session_switched` / `session_closed`.
    #[allow(dead_code)]
    pub fn forget_session(&mut self, client: &mut graffitty_client_core::client::Client) {
        self.clear_streams();
        cancel_pending_tickets(&mut self.pending, |ticket| client.cancel_request(ticket));
        self.unavailable.clear();
        self.activated.clear();
    }

    /// Drops any GPU stream or unavailability state for `id` so a subsequent
    /// `offer` can re-negotiate GPU sharing (e.g. after `chromium.restart` or
    /// crash recovery).
    pub fn reset(&mut self, id: u64) {
        self.release_held(id);
        self.offer_after.remove(&id);
        self.unavailable.remove(&id);
        self.activated.retain(|&pane| pane != id);
        if let Some(s) = self.streams.remove(&id) {
            #[cfg(target_os = "windows")]
            if let Some((_, frame)) = &s.frame {
                self.retired.push(frame.image.clone());
            }
            s.stop();
        }
    }

    /// Called when the server reports `chromium_gpu_state { active: false }`.
    /// Resets the stream instead of leaving `rejected = true` so a restarted
    /// or recovered Chromium can re-negotiate GPU sharing.
    ///
    /// The last frame stays on screen until the encoded stream shows its first
    /// one, and a repeatedly failing stream waits between offers.
    pub fn inactive(&mut self, id: u64) {
        let last = self
            .streams
            .get_mut(&id)
            .and_then(|stream| stream.frame.take())
            .map(|(_, frame)| frame)
            .or_else(|| self.held.remove(&id));
        self.reset(id);
        if let Some(frame) = last {
            self.held.insert(id, frame);
        }
        self.offer_after.insert(id, Instant::now() + OFFER_RETRY);
    }

    /// Marks an offer/confirm failure as rejected so `offer` does not spam the
    /// server on every frame until `reset(id)` or `forget_server()` is called.
    fn mark_rejected(&mut self, id: u64) {
        self.activated.retain(|&pane| pane != id);
        if let Some(s) = self.streams.get_mut(&id) {
            #[cfg(target_os = "windows")]
            if let Some((_, frame)) = s.frame.take() {
                self.retired.push(frame.image);
            }
            #[cfg(not(target_os = "windows"))]
            {
                s.frame = None;
            }
            s.active = false;
            s.rejected = true;
            s.confirm_deadline = None;
            s.confirm_retry_at = None;
            s.stop();
        }
    }

    /// Drops GPU streams for Chromium panes that no longer exist in workspace
    /// metadata (distinct from unsubscribed background tabs, which stay alive).
    #[allow(dead_code)]
    pub fn retain_existing(&mut self, mut exists: impl FnMut(u64) -> bool) {
        self.unavailable.retain(|&id| exists(id));
        self.offer_after.retain(|&id, _| exists(id));
        for id in self.held.keys().copied().filter(|&id| !exists(id)).collect::<Vec<_>>() {
            self.release_held(id);
        }
        self.activated.retain(|&id| exists(id));
        self.streams.retain(|&id, s| {
            if exists(id) {
                true
            } else {
                #[cfg(target_os = "windows")]
                if let Some((_, frame)) = s.frame.take() {
                    self.retired.push(frame.image);
                }
                #[cfg(not(target_os = "windows"))]
                let _ = s;
                false
            }
        });
    }

    /// Captures pane `id`'s active GPU surface for Push/Pull transition rendering.
    #[allow(dead_code)]
    pub fn snapshot(&self, id: u64) -> Option<SurfaceSnapshot> {
        #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
        crate::terminal_bench::note_tab_snapshot("browser");
        let s = self.streams.get(&id)?;
        if s.rejected {
            return None;
        }
        let (_, frame) = s.frame.as_ref()?;
        Some(SurfaceSnapshot { frame: frame.clone() })
    }

    /// Captures active GPU surfaces for every pane in `ids` (e.g. `ui.subscribed`)
    /// for Push/Pull tab transition rendering.
    #[allow(dead_code)]
    pub fn snapshots(&self, ids: impl IntoIterator<Item = u64>) -> BTreeMap<u64, SurfaceSnapshot> {
        ids.into_iter()
            .filter_map(|id| self.snapshot(id).map(|snap| (id, snap)))
            .collect()
    }

    /// Retires a previously captured transition snapshot's GPU image on Windows.
    #[allow(dead_code)]
    pub fn retire_snapshot(&mut self, snapshot: SurfaceSnapshot) {
        #[cfg(target_os = "windows")]
        self.retired.push(snapshot.frame.image);
        #[cfg(not(target_os = "windows"))]
        let _ = snapshot;
    }

    pub fn poll(
        &mut self,
        client: &mut graffitty_client_core::client::Client,
        subscribed: &[SessionId],
    ) -> Result<bool> {
        let now = Instant::now();
        let mut changed = false;
        for (r, id, kind, generation) in std::mem::take(&mut self.pending) {
            match client.take_reply(r) {
                Some(Ok(reply)) => {
                    if kind == PendingKind::Confirm
                        && let Some(s) = self
                            .streams
                            .get_mut(&id)
                            .filter(|s| generation.ptr_eq(&Arc::downgrade(&s.stop)) && !s.rejected)
                    {
                        let active = reply["active"] == true || reply["result"]["active"] == true;
                        if active {
                            let was_active = s.active;
                            s.active = true;
                            s.confirm_deadline = None;
                            s.confirm_retry_at = None;
                            if !was_active {
                                self.activated.push(id);
                            }
                            changed |= subscribed.contains(&SessionId(id));
                        } else if s.confirm_deadline.is_some_and(|d| now < d) {
                            s.confirm_retry_at = Some(now + CONFIRM_RETRY);
                            let wake = self.wake.clone();
                            let _ = std::thread::Builder::new()
                                .name("GPUI Chromium confirm retry".into())
                                .spawn(move || {
                                    std::thread::sleep(CONFIRM_RETRY);
                                    let _ = wake.try_send(());
                                });
                        } else {
                            let stop = Arc::downgrade(&s.stop);
                            self.mark_rejected(id);
                            let r = client.request_async(json!({"type":"chromium_gpu_reject","session":id}))?;
                            self.pending.push((r, id, PendingKind::Reject, stop));
                            changed |= subscribed.contains(&SessionId(id));
                        }
                    }
                }
                Some(Err(_))
                    if self
                        .streams
                        .get(&id)
                        .is_some_and(|s| generation.ptr_eq(&Arc::downgrade(&s.stop))) =>
                {
                    if kind != PendingKind::Reject {
                        self.mark_rejected(id);
                        changed |= subscribed.contains(&SessionId(id));
                    }
                }
                None => self.pending.push((r, id, kind, generation)),
                _ => {}
            }
        }
        // Keep active GPU streams alive across tab switches (unsubscribe);
        // never send `chromium_gpu_reject` merely because a tab is backgrounded.
        let mut replaced = Vec::new();
        for (&id, s) in &mut self.streams {
            if s.rejected {
                continue;
            }
            let is_subscribed = subscribed.contains(&SessionId(id));
            let m = std::mem::take(&mut *s.mail.lock().unwrap());
            if m.failed {
                s.rejected = true;
                s.active = false;
                #[cfg(target_os = "windows")]
                if let Some((_, frame)) = s.frame.take() {
                    self.retired.push(frame.image);
                }
                #[cfg(not(target_os = "windows"))]
                {
                    s.frame = None;
                }
                s.confirm_deadline = None;
                s.confirm_retry_at = None;
                s.stop();
                changed |= is_subscribed;
                let r = client.request_async(json!({"type":"chromium_gpu_reject","session":id}))?;
                self.pending.push((r, id, PendingKind::Reject, Arc::downgrade(&s.stop)));
                continue;
            }
            if m.proof {
                s.confirm_deadline = Some(now + CONFIRM_WINDOW);
                s.confirm_retry_at = None;
                let r = client.request_async(json!({"type":"chromium_gpu_confirm","session":id}))?;
                self.pending.push((r, id, PendingKind::Confirm, Arc::downgrade(&s.stop)));
            } else if let Some(retry_at) = s.confirm_retry_at
                && now >= retry_at
            {
                s.confirm_retry_at = None;
                let r = client.request_async(json!({"type":"chromium_gpu_confirm","session":id}))?;
                self.pending.push((r, id, PendingKind::Confirm, Arc::downgrade(&s.stop)));
            }
            if m.frame.is_some() {
                replaced.push(id);
                #[cfg(target_os = "windows")]
                if let Some((_, old)) = s.frame.replace(m.frame.unwrap()) {
                    self.retired.push(old.image);
                }
                #[cfg(not(target_os = "windows"))]
                {
                    s.frame = m.frame;
                }
                if !s.active {
                    s.active = true;
                    self.activated.push(id);
                }
                changed |= is_subscribed;
            }
        }
        for id in replaced {
            self.release_held(id);
        }
        Ok(changed)
    }

    /// The page, cut to `clip`'s rounded rectangle (its pane).
    pub fn picture(&self, id: u64, clip: (Bounds<Pixels>, Pixels)) -> Option<(f32, f32, AnyElement)> {
        let Some(s) = self.streams.get(&id).filter(|s| s.frame.is_some()) else {
            return self.preview_picture(id, clip);
        };
        #[cfg(target_os = "macos")]
        {
            let (n, frame) = s.frame.clone()?;
            let painted = s.painted.clone();
            let mail = s.mail.clone();
            let wake = self.wake.clone();
            Some((
                frame.get_width() as f32,
                frame.get_height() as f32,
                canvas(
                    |_, _, _| (),
                    move |bounds, _, win, _| {
                        if paint_frame(&frame, bounds, clip, win) {
                            painted.set(Some((n, bounds)));
                        } else {
                            // Reject only this stream generation. The server can
                            // resume sending previews when direct import fails.
                            mail.lock().unwrap().failed = true;
                            let _ = wake.try_send(());
                        }
                    },
                )
                .size_full()
                .into_any_element(),
            ))
        }
        #[cfg(target_os = "windows")]
        {
            let (_, frame) = s.frame.clone()?;
            let image = frame.image;
            let mail = s.mail.clone();
            let wake = self.wake.clone();
            Some((
                frame.width.max(1.),
                frame.height.max(1.),
                canvas(
                    |_, _, _| (),
                    move |bounds, _, win, _| {
                        let (visible, corners) = clip_to_pane(bounds, clip);
                        let painted = win.paint_image(visible, bounds, corners, image.clone(), 0, false).is_ok();
                        reject_unpainted(painted, &mail, &wake);
                    },
                )
                .size_full()
                .into_any_element(),
            ))
        }
    }

    /// Read-only live preview of `id` for cross-window pane drag (does not
    /// overwrite the source window's `painted` hit-test bounds).
    pub fn preview_picture(&self, id: u64, clip: (Bounds<Pixels>, Pixels)) -> Option<(f32, f32, AnyElement)> {
        Some(SurfaceSnapshot { frame: self.frame(id)?.clone() }.element(clip))
    }
}

#[cfg(test)]
mod tests {
    use super::{Mail, clip_to_pane, reject_unpainted};
    use gpui::{Bounds, Corners, point, px, size};
    use std::sync::Mutex;

    #[test]
    fn unpainted_frame_rejects_its_stream_generation() {
        let mail = Mutex::new(Mail::default());
        let (wake, woken) = async_channel::bounded(1);
        reject_unpainted(true, &mail, &wake);
        assert!(!mail.lock().unwrap().failed);
        assert!(woken.try_recv().is_err());

        reject_unpainted(false, &mail, &wake);
        assert!(mail.lock().unwrap().failed);
        assert!(woken.try_recv().is_ok());
    }

    #[test]
    fn a_page_rounds_only_bottom_corners_under_toolbar_without_cropping_top() {
        let pane = Bounds::new(point(px(10.), px(20.)), size(px(800.), px(600.)));
        let page = Bounds::new(point(px(10.), px(104.)), size(px(800.), px(516.)));
        let (visible, corners) = clip_to_pane(page, (pane, px(12.)));
        assert_eq!(visible, page);
        assert_eq!(
            corners,
            Corners {
                top_left: px(0.),
                top_right: px(0.),
                bottom_right: px(12.),
                bottom_left: px(12.),
            }
        );

        // Letterboxed page inside pane does not round interior edges.
        let letterboxed = Bounds::new(point(px(60.), px(104.)), size(px(700.), px(516.)));
        let (vis_lb, corners_lb) = clip_to_pane(letterboxed, (pane, px(12.)));
        assert_eq!(vis_lb, letterboxed);
        assert_eq!(corners_lb, Corners::default());
    }

    #[test]
    fn cancel_pending_tickets_cancels_all_in_flight_gpu_requests_and_empties_queue() {
        let mut pending = vec![
            (11_u64, 1_u64, super::PendingKind::Offer, ()),
            (12_u64, 1_u64, super::PendingKind::Confirm, ()),
            (13_u64, 2_u64, super::PendingKind::Reject, ()),
        ];
        let mut cancelled = Vec::new();
        super::cancel_pending_tickets(&mut pending, |ticket| cancelled.push(ticket));
        assert_eq!(cancelled, vec![11, 12, 13]);
        assert!(pending.is_empty());
    }

    #[test]
    fn local_peer_gets_no_gpu_offer_without_a_render_device() {
        use graffitty_client_core::{client::Client, transport::ClientTransport};
        use graffitty_session_transport as ipc;
        #[cfg(target_os = "macos")]
        let dir = tempfile::tempdir().unwrap();
        #[cfg(target_os = "macos")]
        let path = {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
            dir.path().join("gpu")
        };
        #[cfg(target_os = "windows")]
        let path = std::path::PathBuf::from(format!(r"\\.\pipe\graffitty-gpu-offer-test-{}", std::process::id()));
        let listener = ipc::bind(&path).unwrap();
        let peer = ipc::Peer::new(ipc::connect(&format!("ipc://{}", path.display())).unwrap());
        let mut owner = ipc::Peer::new(ipc::accept(&listener).unwrap());
        let mut client = Client::new(ClientTransport::Local(peer));
        assert_eq!(client.local_peer_pid(), Some(std::process::id()));
        let (wake, _rx) = async_channel::bounded(1);
        let mut gpu = super::Gpu {
            #[cfg(target_os = "macos")]
            renderer: None,
            #[cfg(target_os = "windows")]
            adapter_luid: None,
            #[cfg(target_os = "windows")]
            retired: Vec::new(),
            wake,
            streams: Default::default(),
            pending: Vec::new(),
            unavailable: Default::default(),
            activated: Vec::new(),
            held: Default::default(),
            offer_after: Default::default(),
        };
        gpu.offer(1001, &mut client).unwrap();
        assert!(gpu.streams.is_empty() && gpu.pending.is_empty());
        assert!(gpu.unavailable.is_empty(), "no device must not permanently reject the pane");
        assert_eq!(client.pending_request_count(), 0);
        assert_eq!(owner.read().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
    }

    #[test]
    fn gpu_stream_lifecycle_stops_rejected_and_removed_panes_and_retires_snapshots() {
        use super::{Gpu, Stream};
        use std::collections::{BTreeMap, HashSet};
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };

        let (wake, _rx) = async_channel::bounded(1);
        let stop1 = Arc::new(AtomicBool::new(false));
        let stop2 = Arc::new(AtomicBool::new(false));
        let make_stream = |stop: Arc<AtomicBool>| Stream {
            mail: Arc::new(Mutex::new(Mail::default())),
            stop,
            frame: None,
            #[cfg(target_os = "macos")]
            waiter: None,
            #[cfg(target_os = "macos")]
            painted: Default::default(),
            active: true,
            rejected: false,
            confirm_deadline: None,
            confirm_retry_at: None,
        };
        let mut streams = BTreeMap::new();
        streams.insert(1001, make_stream(stop1.clone()));
        streams.insert(1002, make_stream(stop2.clone()));

        let mut gpu = Gpu {
            #[cfg(target_os = "macos")]
            renderer: None,
            #[cfg(target_os = "windows")]
            adapter_luid: None,
            #[cfg(target_os = "windows")]
            retired: Vec::new(),
            wake,
            streams,
            pending: Vec::new(),
            unavailable: HashSet::from([1001, 1002]),
            activated: vec![1001, 1002],
            held: Default::default(),
            offer_after: Default::default(),
        };

        assert!(gpu.is_active(1001) && gpu.is_active(1002));
        assert!(gpu.snapshot(1001).is_none());
        assert_eq!(gpu.take_activated(), vec![1001, 1002]);
        assert!(gpu.take_activated().is_empty());

        // Rejecting a stream marks it inactive and stops its worker.
        gpu.mark_rejected(1001);
        assert!(!gpu.is_active(1001));
        assert!(stop1.load(Ordering::Acquire));
        assert!(gpu.snapshot(1001).is_none());

        // Retaining only pane 1001 drops removed pane 1002 and triggers Stream::drop stop.
        gpu.retain_existing(|id| id == 1001);
        assert!(!gpu.is_active(1002));
        assert!(stop2.load(Ordering::Acquire));
        assert!(!gpu.unavailable.contains(&1002));

        // Reporting inactive resets the stream and unavailability so it can re-negotiate.
        gpu.inactive(1001);
        assert!(!gpu.streams.contains_key(&1001));
        assert!(!gpu.unavailable.contains(&1001));
        assert!(gpu.offer_after.contains_key(&1001), "a stopped stream waits before its next offer");
        gpu.reset(1001);
        assert!(!gpu.offer_after.contains_key(&1001), "a restarted browser offers at once");

        // A reconnect can reuse the pane ID, but must negotiate a new stream.
        let reconnected = Arc::new(AtomicBool::new(false));
        gpu.streams.insert(1001, make_stream(reconnected.clone()));
        gpu.activated.push(1001);
        gpu.unavailable.insert(1002);
        gpu.forget_server();
        assert!(reconnected.load(Ordering::Acquire));
        assert!(!gpu.is_active(1001) && !gpu.has_frame(1001));
        assert!(gpu.take_activated().is_empty());
        assert!(gpu.unavailable.is_empty());

        #[cfg(target_os = "windows")]
        {
            for (width, height) in [(8, 4), (24, 32)] {
                let raster = image::RgbaImage::from_pixel(width, height, image::Rgba([255, 0, 0, 255]));
                let render = Arc::new(gpui::RenderImage::new(vec![image::Frame::new(raster)]));
                let original = Arc::downgrade(&render);
                let mut stream = make_stream(Arc::new(AtomicBool::new(false)));
                stream.frame = Some((1, super::FrameData { image: render, width: width as f32, height: height as f32 }));
                gpu.streams.insert(1001, stream);
                let snap = gpu.snapshot(1001).unwrap();
                gpu.retain_existing(|_| false);
                assert!(gpu.snapshot(1001).is_none());
                assert_eq!(gpu.retired.len(), 1);
                gpu.retired.clear();
                assert_eq!(snap.size(), (width as f32, height as f32));
                assert!(Arc::ptr_eq(&snap.frame.image, &original.upgrade().unwrap()));
                gpu.retire_snapshot(snap);
                assert_eq!(gpu.retired.len(), 1);
                gpu.retired.clear();
                assert!(original.upgrade().is_none());
            }
        }
    }
}
