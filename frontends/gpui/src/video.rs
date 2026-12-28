//! Consume interdependent hardware video packets in order, off the UI thread.
use super::*;
use graffitty_chromium_video::{Codec, DecodeError, Decoded, Decoder};
use graffitty_protocol::{ChromiumRegion, ChromiumVideoHeader as Header};
use std::collections::VecDeque;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};

/// Pictures decoded between two UI frames are shown on consecutive frames instead of
/// replacing each other.
const PRESENTATION_QUEUE: usize = 2;
/// Bounded packet queue to the decoder worker.
const PACKET_QUEUE: usize = 32;
/// Retry transient hardware decoder allocation failures before rejecting a codec.
const VIDEO_START_ATTEMPTS: u32 = 3;
const VIDEO_START_RETRY_MS: u64 = 250;

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn parse_android_decoder_probe(raw: &str) -> Vec<(Codec, String)> {
    let mut found = Vec::new();
    for line in raw.lines() {
        let Some((codec_name, impl_name)) = line.split_once('=') else {
            continue;
        };
        let impl_name = impl_name.trim();
        if impl_name.is_empty() {
            continue;
        }
        let Some(codec) = Codec::parse(codec_name.trim()) else {
            continue;
        };
        if !found.iter().any(|(c, _)| *c == codec) {
            found.push((codec, impl_name.to_owned()));
        }
    }
    found.sort_by_key(|(c, _)| {
        Codec::PREFERENCE
            .iter()
            .position(|pref| pref == c)
            .unwrap_or(usize::MAX)
    });
    found
}

#[cfg(target_os = "android")]
fn android_decoders() -> &'static [(Codec, String)] {
    static DECODERS: std::sync::OnceLock<Vec<(Codec, String)>> = std::sync::OnceLock::new();
    DECODERS.get_or_init(|| {
        let raw = gpui_mobile::android::graffitty::probe_video_decoders();
        parse_android_decoder_probe(&raw)
    })
}

#[cfg(target_os = "android")]
fn decoder_implementation(codec: Codec) -> Option<&'static str> {
    android_decoders()
        .iter()
        .find(|(c, _)| *c == codec)
        .map(|(_, name)| name.as_str())
}

pub fn configure(options: &mut AttachOptions) {
    #[cfg(target_os = "android")]
    let codecs = android_decoders()
        .iter()
        .map(|(c, _)| c.name())
        .collect::<Vec<_>>();
    #[cfg(not(target_os = "android"))]
    let codecs = graffitty_chromium_video::decoders()
        .iter()
        .map(|c| c.name())
        .collect::<Vec<_>>();
    if !codecs.is_empty() {
        options
            .capabilities
            .insert("chromium_video".into(), json!(codecs));
    }
}

/// What a Chromium frame's `format` says its bytes are.
#[derive(Debug, PartialEq)]
pub enum Format {
    Png,
    /// The server could not make video; the frame carries a message instead.
    Error,
    Encoded(Codec),
    Unsupported(String),
}

impl Format {
    pub fn of(header: &Value) -> Self {
        match header["format"].as_str() {
            Some("png") => Self::Png,
            Some("error") => Self::Error,
            Some(name) => Codec::parse(name).map_or_else(|| Self::Unsupported(name.to_owned()), Self::Encoded),
            None => Self::Unsupported("unknown".into()),
        }
    }
}

/// The message of an `error` frame.
fn error_text(header: &Value) -> String {
    header["error"].as_str().filter(|s| !s.is_empty()).unwrap_or("Chromium video error").to_owned()
}

/// A page picture that is ready to paint.
#[derive(Clone)]
pub struct Picture {
    pub image: Arc<RenderImage>,
    pub source: [u32; 2],
    pub bounds: Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
    /// `None` for a PNG.
    pub codec: Option<Codec>,
    /// The part of the page it shows, or all of it.
    pub part: Option<ChromiumRegion>,
}

/// A PNG or JPEG picture, and the part of the page it shows.
type Encoded = (Vec<u8>, Option<ChromiumRegion>);
type Shown = (Arc<RenderImage>, Option<ChromiumRegion>);

impl Picture {
    fn png((image, part): Shown) -> Self {
        let size = image.size(0);
        Self {
            source: [size.width.0.max(1) as u32, size.height.0.max(1) as u32],
            image,
            bounds: Default::default(),
            codec: None,
            part,
        }
    }

    /// The transport's name for the info line.
    pub fn transport(&self) -> &'static str {
        match self.codec {
            None => "PNG",
            Some(Codec::H264) => "H.264",
            Some(Codec::Hevc) => "HEVC",
            Some(Codec::Av1) => "AV1",
        }
    }

    /// The whole page inside its area, for previews.
    pub fn preview(&self) -> AnyElement {
        let image = self.image.clone();
        canvas(
            |_, _, _| (),
            move |rect, _, window, _| {
                let page = ObjectFit::Contain.get_bounds(rect, image.size(0));
                let _ = window.paint_image(page, page, Default::default(), image.clone(), 0, false);
            },
        )
        .size_full()
        .into_any_element()
    }
}

type DecodedPng = std::result::Result<Arc<RenderImage>, String>;

/// Decodes a pane's PNGs off the UI thread. The pane keeps its last picture
/// until the next one is ready: painting an undecoded image leaves it blank.
struct PngDecode {
    done: Arc<Mutex<Option<DecodedPng>>>,
    /// The newest PNG received during this decode. Older ones are skipped.
    next: Option<Encoded>,
    part: Option<ChromiumRegion>,
    _task: Task<()>,
}

fn decode_png(bytes: Vec<u8>, renderer: SvgRenderer) -> DecodedPng {
    Image::from_bytes(ImageFormat::Png, bytes).to_image_data(renderer).map_err(|error| error.to_string())
}

impl PngDecode {
    fn start((bytes, part): Encoded, wake: async_channel::Sender<()>, cx: &App) -> Self {
        let done = Arc::new(Mutex::new(None));
        let (result, renderer) = (done.clone(), cx.svg_renderer());
        let task = cx.background_executor().spawn(async move {
            *result.lock().unwrap() = Some(decode_png(bytes, renderer));
            let _ = wake.try_send(());
        });
        Self { done, next: None, part, _task: task }
    }
}

#[derive(Default)]
pub struct PngDecodes(BTreeMap<u64, PngDecode>);

impl PngDecodes {
    pub fn push(&mut self, id: u64, bytes: Encoded, wake: &async_channel::Sender<()>, cx: &App) {
        self.push_with(id, bytes, |bytes| PngDecode::start(bytes, wake.clone(), cx));
    }

    fn push_with(&mut self, id: u64, bytes: Encoded, start: impl FnOnce(Encoded) -> PngDecode) {
        match self.0.get_mut(&id) {
            Some(decode) => decode.next = Some(bytes),
            None => {
                self.0.insert(id, start(bytes));
            }
        }
    }

    /// Forgets a pane's unfinished pictures, so none replaces a newer frame.
    pub fn cancel(&mut self, id: u64) {
        self.0.remove(&id);
    }

    pub fn retain(&mut self, mut keep: impl FnMut(u64) -> bool) {
        self.0.retain(|&id, _| keep(id));
    }

    /// Takes the finished pictures and starts the PNGs that waited for them.
    fn take_ready(&mut self, start: impl Fn(Encoded) -> PngDecode) -> Vec<(u64, Shown)> {
        let mut ready = Vec::new();
        self.0.retain(|&id, decode| {
            let Some(result) = decode.done.lock().unwrap().take() else {
                return true;
            };
            match result {
                Ok(image) => ready.push((id, (image, decode.part))),
                Err(error) => eprintln!("Chromium {id} PNG: {error}"),
            }
            let Some(bytes) = decode.next.take() else {
                return false;
            };
            *decode = start(bytes);
            true
        });
        ready
    }
}

/// Flow acknowledgement flushed when a decoder consumes, drops, or releases frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PendingAck {
    pub session: u64,
    pub frame: u64,
    pub held_ms: u64,
}

#[derive(Default)]
struct Output {
    ack: Option<u64>,
    rasters: VecDeque<Arc<RenderImage>>,
    failed: bool,
    error: Option<String>,
}

struct PanicReport {
    output: std::sync::Weak<Mutex<Output>>,
    wake: async_channel::Sender<()>,
}

impl Drop for PanicReport {
    fn drop(&mut self) {
        if std::thread::panicking()
            && let Some(output) = self.output.upgrade()
        {
            let mut out = output.lock().unwrap_or_else(|e| e.into_inner());
            out.failed = true;
            out.error = Some("Hardware video decoder worker crashed".into());
            drop(out);
            let _ = self.wake.try_send(());
        }
    }
}

struct Worker {
    packets: mpsc::SyncSender<(u64, Vec<u8>)>,
    output: Arc<Mutex<Output>>,
    stop: Arc<AtomicBool>,
    /// The part of the page this decoder's pictures show. Another part starts
    /// another epoch, and so another decoder.
    part: Option<ChromiumRegion>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

pub struct Stream {
    codec: Option<Codec>,
    epoch: Option<u64>,
    sequence: Option<u64>,
    source: [u32; 2],
    waiting_key: bool,
    last_reset: Option<Instant>,
    start_failures: u32,
    retry_at: Option<Instant>,
    submitted: u64,
    acknowledged: u64,
    /// Arrival time plus initial datagram queue wait (`held_ms`) per submitted flow frame.
    arrivals: BTreeMap<u64, (Instant, u64)>,
    error: Option<String>,
    worker: Option<Worker>,
}

impl Default for Stream {
    fn default() -> Self {
        Self {
            codec: None,
            epoch: None,
            sequence: None,
            source: [0, 0],
            waiting_key: true,
            last_reset: None,
            start_failures: 0,
            retry_at: None,
            submitted: 0,
            acknowledged: 0,
            arrivals: BTreeMap::new(),
            error: None,
            worker: None,
        }
    }
}

impl Stream {
    // The reset travels over the reliable control channel. Give the server
    // time to deliver the keyframe before resetting its send window again.
    fn request_reset(&mut self, now: Instant) -> bool {
        if self.last_reset.is_some_and(|last| now.duration_since(last) < Duration::from_secs(1)) {
            return false;
        }
        self.last_reset = Some(now);
        true
    }

    /// Counts a decoder that did not start. Returns how long to wait before
    /// the next attempt, or `None` after the last one: the caller then rejects
    /// the codec, and the next codec starts with a clean count.
    fn start_failed(&mut self, now: Instant, reason: &str) -> Option<Duration> {
        self.waiting_key = true;
        self.start_failures = self.start_failures.saturating_add(1);
        if self.start_failures >= VIDEO_START_ATTEMPTS {
            self.start_failures = 0;
            self.retry_at = None;
            self.error = Some(reason.to_owned());
            return None;
        }
        let delay = Duration::from_millis(VIDEO_START_RETRY_MS * u64::from(self.start_failures));
        self.retry_at = Some(now + delay);
        Some(delay)
    }

    fn ack_up_to(&mut self, id: u64, frame: u64) -> Option<PendingAck> {
        if frame == 0 || frame <= self.acknowledged {
            return None;
        }
        self.acknowledged = frame;
        let held_ms = self
            .arrivals
            .get(&frame)
            .map(|&(at, extra)| {
                extra.saturating_add(at.elapsed().as_millis().min(u64::MAX as u128) as u64)
            })
            .unwrap_or(0);
        self.arrivals.retain(|&flow, _| flow > frame);
        Some(PendingAck {
            session: id,
            frame,
            held_ms,
        })
    }

    /// Drops the active decoder worker and flushes any submitted unacknowledged
    /// frames so the server's flow window never stalls.
    fn drop_worker(&mut self, id: u64) -> Option<PendingAck> {
        self.worker = None;
        self.ack_up_to(id, self.submitted)
    }

    /// Releases the decoder (e.g. mobile suspend/resume) without treating it as
    /// a codec failure: resets retry/failure state and waits for a keyframe.
    fn release_decoder(&mut self, id: u64) -> Option<PendingAck> {
        self.retry_at = None;
        self.start_failures = 0;
        self.last_reset = None;
        self.waiting_key = true;
        self.drop_worker(id)
    }
}

/// Drops the video stream for `id` (e.g. PNG fallback) and returns any pending
/// flow acknowledgement that must be flushed to the server.
#[allow(dead_code)]
pub fn release(streams: &mut BTreeMap<u64, Stream>, id: u64) -> Option<PendingAck> {
    streams
        .remove(&id)
        .and_then(|mut stream| stream.release_decoder(id))
}

/// Releases every active hardware decoder (e.g. mobile suspend/resume) without
/// rejecting negotiated codecs, returning all pending flow acknowledgements.
#[allow(dead_code)]
pub fn release_all(streams: &mut BTreeMap<u64, Stream>) -> Vec<PendingAck> {
    streams
        .iter_mut()
        .filter_map(|(&id, stream)| stream.release_decoder(id))
        .collect()
}

fn texture(mut frame: Decoded) -> Result<Arc<RenderImage>> {
    for pixel in frame.rgba.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    let buffer = image::RgbaImage::from_raw(frame.width, frame.height, frame.rgba)
        .ok_or_else(|| anyhow::anyhow!("Invalid decoder output dimensions"))?;
    Ok(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])))
}

impl Worker {
    fn start(codec: Codec, header: &Header, wake: async_channel::Sender<()>) -> Result<Self> {
        #[cfg(target_os = "android")]
        let mut decoder = {
            let impl_name = decoder_implementation(codec)
                .ok_or_else(|| anyhow::anyhow!("No hardware {} decoder available", codec.name()))?;
            Decoder::named(codec, impl_name, header.width, header.height)
                .map_err(anyhow::Error::msg)?
        };
        #[cfg(not(target_os = "android"))]
        let mut decoder = {
            Decoder::new(codec).map_err(anyhow::Error::msg)?
        };
        let (packets, incoming) = mpsc::sync_channel::<(u64, Vec<u8>)>(PACKET_QUEUE);
        let output = Arc::new(Mutex::new(Output::default()));
        let publish = Arc::downgrade(&output);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_worker = stop.clone();
        std::thread::Builder::new()
            .name("GPUI browser video".into())
            .spawn(move || {
                let _panic = PanicReport {
                    output: publish.clone(),
                    wake: wake.clone(),
                };
                let mut run = || -> Result<()> {
                    let mut pending: Option<(u64, Vec<u8>)> = None;
                    let mut draining = false;
                    let mut delayed: Option<Instant> = None;
                    while !stop_worker.load(Ordering::Relaxed) && publish.strong_count() != 0 {
                        if pending.is_none() {
                            let next = if draining {
                                incoming
                                    .try_recv()
                                    .map_err(|e| matches!(e, mpsc::TryRecvError::Disconnected))
                            } else {
                                #[cfg(target_os = "ios")]
                                {
                                    incoming.recv().map_err(|_| true)
                                }
                                #[cfg(not(target_os = "ios"))]
                                {
                                    incoming
                                        .recv_timeout(Duration::from_millis(4))
                                        .map_err(|e| {
                                            matches!(e, mpsc::RecvTimeoutError::Disconnected)
                                        })
                                }
                            };
                            match next {
                                Ok(packet) => pending = Some(packet),
                                Err(true) => break,
                                Err(false) => {}
                            }
                        }
                        let decoded = match pending.as_ref() {
                            Some((_, bytes)) => decoder.decode(bytes),
                            None => decoder.poll(),
                        };
                        let (accepted, decoded) =
                            if matches!(decoded, Err(DecodeError::Backpressure)) {
                                // Keep the access unit ahead of the bounded input queue.
                                // Polling returns output buffers to the codec and presents
                                // frames even while its input pool is temporarily full.
                                let polled = decoder.poll();
                                if !matches!(polled, Ok(Some(_))) {
                                    std::thread::sleep(Duration::from_millis(4));
                                }
                                (None, polled)
                            } else {
                                let ack = pending.take().map(|(number, _)| number);
                                (ack, decoded)
                            };
                        let picture = match decoded {
                            Ok(frame) => frame,
                            Err(DecodeError::Backpressure) => {
                                if pending.is_some() && delayed.is_none() {
                                    delayed = Some(Instant::now());
                                }
                                if delayed.is_some_and(|at| at.elapsed() > Duration::from_secs(2)) {
                                    anyhow::bail!("Hardware decoder did not present a picture");
                                }
                                continue;
                            }
                            Err(err) => return Err(anyhow::Error::new(err)),
                        };
                        if picture.is_some() {
                            delayed = None;
                            draining = true;
                        } else {
                            draining = false;
                            if (accepted.is_some() || pending.is_some()) && delayed.is_none() {
                                delayed = Some(Instant::now());
                            }
                            if delayed.is_some_and(|at| at.elapsed() > Duration::from_secs(2)) {
                                anyhow::bail!("Hardware decoder did not present a picture");
                            }
                        }
                        let raster = picture.map(texture).transpose()?;
                        if accepted.is_some() || raster.is_some() {
                            let Some(output) = publish.upgrade() else {
                                break;
                            };
                            let superseded = {
                                let mut out = output.lock().unwrap();
                                if let Some(number) = accepted {
                                    out.ack = Some(out.ack.map_or(number, |prev| prev.max(number)));
                                }
                                if let Some(image) = raster {
                                    let oldest = (out.rasters.len() >= PRESENTATION_QUEUE)
                                        .then(|| out.rasters.pop_front())
                                        .flatten();
                                    out.rasters.push_back(image);
                                    oldest
                                } else {
                                    None
                                }
                            };
                            drop(superseded);
                            let _ = wake.try_send(());
                        }
                    }
                    Ok(())
                };
                if let Err(e) = run() {
                    eprintln!("Chromium {} decoder: {e}", codec.name());
                    let Some(output) = publish.upgrade() else {
                        return;
                    };
                    let mut out = output.lock().unwrap();
                    out.failed = true;
                    out.error = Some(e.to_string());
                    drop(out);
                    let _ = wake.try_send(());
                }
            })?;
        Ok(Self {
            packets,
            output,
            stop,
            part: header.region,
        })
    }
}

impl Desktop {
    #[allow(dead_code)]
    pub fn encoded_frame(&mut self, header: Header, bytes: Vec<u8>, codec: Codec) -> Result<()> {
        self.encoded_frame_with_held_ms(header, bytes, codec, 0)
    }

    /// Consumes an encoded Chromium video frame, incorporating any datagram
    /// queue wait `datagram_held_ms` into its `chromium_ack` `held_ms`.
    #[allow(dead_code)]
    pub fn encoded_frame_with_held_ms(
        &mut self,
        header: Header,
        bytes: Vec<u8>,
        codec: Codec,
        datagram_held_ms: u64,
    ) -> Result<()> {
        let id = header.session;
        let arrived = Instant::now();
        {
            let stream = self.video.entry(id).or_default();
            stream.source = [header.source_width, header.source_height];
            let discontinuous = stream.codec != Some(codec)
                || stream.epoch != Some(header.epoch)
                || stream.sequence.and_then(|s| s.checked_add(1)) != Some(header.sequence);
            if discontinuous {
                stream.waiting_key = true;
            }
            if stream.waiting_key {
                // Between attempts to start a decoder, frames are neither decodable
                // nor a reason to ask for another keyframe; still acknowledge them.
                if stream.retry_at.is_some_and(|at| arrived < at) {
                    return self.ack_unsubmitted(id, header.frame, arrived, datagram_held_ms);
                }
                stream.retry_at = None;
                if !header.key {
                    // Keep the existing decoder alive across sequence gaps within the
                    // same (codec, epoch) and ask for a recovery keyframe.
                    let request = stream.request_reset(arrived);
                    self.ack_unsubmitted(id, header.frame, arrived, datagram_held_ms)?;
                    if !request { return Ok(()); }
                    self.connection
                        .client
                        .send(&json!({"type":"chromium_video_reset","session":id}))?;
                    return Ok(());
                }
                let needs_worker = stream.worker.is_none()
                    || stream.codec != Some(codec)
                    || stream.epoch != Some(header.epoch);
                if needs_worker {
                    let flush = stream.drop_worker(id);
                    stream.codec = Some(codec);
                    stream.epoch = Some(header.epoch);
                    let started = Worker::start(codec, &header, self.video_wake.clone());
                    match started {
                        Ok(worker) => {
                            stream.worker = Some(worker);
                            stream.start_failures = 0;
                            if let Some(ack) = flush {
                                self.send_video_ack(ack)?;
                            }
                        }
                        Err(err) => {
                            if let Some(ack) = flush {
                                self.send_video_ack(ack)?;
                            }
                            self.ack_unsubmitted(id, header.frame, arrived, datagram_held_ms)?;
                            self.video_start_failed(id, codec, &err.to_string())?;
                            return Ok(());
                        }
                    }
                }
                let stream = self.video.get_mut(&id).unwrap();
                stream.waiting_key = false;
                stream.last_reset = None;
                let prev_err = stream.error.take();
                if let Some(prev) = prev_err
                    && self.browser_notice.get(&id) == Some(&prev)
                {
                    self.browser_notice.remove(&id);
                }
            }
        }
        let stream = self.video.get_mut(&id).unwrap();
        stream.sequence = Some(header.sequence);
        stream.source = [header.source_width, header.source_height];
        let send_result = stream
            .worker
            .as_ref()
            .unwrap()
            .packets
            .try_send((header.frame, bytes));
        match send_result {
            Ok(()) => {
                if header.frame > stream.acknowledged {
                    stream.submitted = stream.submitted.max(header.frame);
                    stream.arrivals.insert(header.frame, (arrived, datagram_held_ms));
                }
            }
            Err(mpsc::TrySendError::Full(_)) => {
                let flush = stream.drop_worker(id);
                stream.waiting_key = true;
                stream.last_reset = Some(arrived);
                if let Some(ack) = flush {
                    self.send_video_ack(ack)?;
                }
                self.ack_unsubmitted(id, header.frame, arrived, datagram_held_ms)?;
                self.connection
                    .client
                    .send(&json!({"type":"chromium_video_reset","session":id}))?;
            }
            Err(mpsc::TrySendError::Disconnected(_)) => {
                let err = stream
                    .worker
                    .as_ref()
                    .and_then(|w| w.output.lock().ok().and_then(|mut out| out.error.take()));
                let flush = stream.drop_worker(id);
                stream.waiting_key = true;
                let message = err.unwrap_or_else(|| {
                    format!("Hardware {} decoder failed; negotiating fallback…", codec.name())
                });
                stream.error = Some(message.clone());
                self.browser_notice.insert(id, message);
                self.browser_info.insert(id);
                if let Some(ack) = flush {
                    self.send_video_ack(ack)?;
                }
                self.ack_unsubmitted(id, header.frame, arrived, datagram_held_ms)?;
                self.reject_video(id, codec)?;
            }
        }
        Ok(())
    }

    /// Handles a `format == "error"` chromium frame: acknowledges the frame
    /// (preserving `datagram_held_ms`), records the error status for the pane,
    /// and returns the message for UI display.
    #[allow(dead_code)]
    pub fn video_error_frame(
        &mut self,
        session: u64,
        header: &Value,
        datagram_held_ms: u64,
    ) -> Result<String> {
        let frame = header["frame"].as_u64().unwrap_or(0);
        let message = error_text(header);
        self.ack_unsubmitted(session, frame, Instant::now(), datagram_held_ms)?;
        let stream = self.video.entry(session).or_default();
        stream.error = Some(message.clone());
        self.browser_notice.insert(session, message.clone());
        self.browser_info.insert(session);
        Ok(message)
    }

    /// Current video error status for pane `id`, if any.
    #[allow(dead_code)]
    pub fn video_error(&self, id: u64) -> Option<&str> {
        self.video.get(&id).and_then(|s| s.error.as_deref())
    }

    /// Releases the decoder for `id` (e.g. PNG fallback) and returns any
    /// pending flow acknowledgement.
    #[allow(dead_code)]
    pub fn release_video(&mut self, id: u64) -> Option<PendingAck> {
        if let Some(err) = self.video.get(&id).and_then(|s| s.error.as_deref())
            && self.browser_notice.get(&id).map(String::as_str) == Some(err)
        {
            self.browser_notice.remove(&id);
        }
        release(&mut self.video, id)
    }

    /// Releases all active hardware decoders (e.g. mobile suspend/resume)
    /// without rejecting negotiated codecs, returning pending acknowledgements.
    #[allow(dead_code)]
    pub fn release_all_video(&mut self) -> Vec<PendingAck> {
        release_all(&mut self.video)
    }

    pub fn send_video_ack(&mut self, ack: PendingAck) -> Result<()> {
        self.connection.client.send(&json!({
            "type": "chromium_ack",
            "session": ack.session,
            "frame": ack.frame,
            "held_ms": ack.held_ms,
        }))?;
        Ok(())
    }

    #[allow(dead_code)]
    pub fn send_video_acks(&mut self, acks: impl IntoIterator<Item = PendingAck>) -> Result<()> {
        for ack in acks {
            self.send_video_ack(ack)?;
        }
        Ok(())
    }

    fn ack_unsubmitted(
        &mut self,
        id: u64,
        frame: u64,
        arrived: Instant,
        extra_held_ms: u64,
    ) -> Result<()> {
        if frame == 0 {
            return Ok(());
        }
        let held_ms = extra_held_ms
            .saturating_add(arrived.elapsed().as_millis().min(u64::MAX as u128) as u64);
        if let Some(stream) = self.video.get_mut(&id) {
            if frame <= stream.acknowledged {
                return Ok(());
            }
            stream.acknowledged = frame;
            stream.arrivals.retain(|&flow, _| flow > frame);
        }
        self.send_video_ack(PendingAck {
            session: id,
            frame,
            held_ms,
        })
    }

    fn video_start_failed(&mut self, id: u64, codec: Codec, reason: &str) -> Result<()> {
        let stream = self.video.entry(id).or_default();
        let flush = stream.drop_worker(id);
        let retry = stream.start_failed(Instant::now(), reason);
        let attempts = stream.start_failures;
        if let Some(ack) = flush {
            self.send_video_ack(ack)?;
        }
        let Some(delay) = retry else {
            self.browser_notice.insert(id, reason.to_owned());
            self.browser_info.insert(id);
            return self.reject_video(id, codec);
        };
        eprintln!(
            "[chromium video] {} decoder did not start ({reason}); retrying ({attempts})",
            codec.name()
        );
        let wake = self.video_wake.clone();
        let _ = std::thread::Builder::new()
            .name("GPUI browser video retry".into())
            .spawn(move || {
                std::thread::sleep(delay);
                let _ = wake.try_send(());
            });
        Ok(())
    }

    fn reject_video(&mut self, id: u64, codec: Codec) -> Result<()> {
        let flush = self
            .video
            .get_mut(&id)
            .and_then(|stream| {
                stream.start_failures = 0;
                stream.retry_at = None;
                stream.waiting_key = true;
                stream.drop_worker(id)
            });
        if let Some(ack) = flush {
            self.send_video_ack(ack)?;
        }
        self.connection.client.send(&json!({
            "type": "chromium_video_reject",
            "session": id,
            "codec": codec.name(),
        }))?;
        Ok(())
    }

    /// Shows the PNG pictures that finished decoding.
    pub fn poll_png(&mut self, cx: &App) -> bool {
        let ready = {
            let wake = &self.video_wake;
            self.png_decodes.take_ready(|bytes| PngDecode::start(bytes, wake.clone(), cx))
        };
        let changed = !ready.is_empty();
        for (id, image) in ready {
            self.show_picture(id, Picture::png(image));
        }
        changed
    }

    fn show_picture(&mut self, id: u64, picture: Picture) {
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        self.gpu.release_held(id);
        let pictures = if picture.part.is_some() { &mut self.browser_parts } else {
            self.drop_browser_part(id);
            &mut self.browsers
        };
        if let Some(old) = pictures.insert(id, picture) {
            self.retired_previews.push(old);
        }
    }

    /// Forgets the sharp part of `id`'s page; its whole picture stays.
    pub(crate) fn drop_browser_part(&mut self, id: u64) {
        if let Some(old) = self.browser_parts.remove(&id) {
            self.retired_previews.push(old);
        }
    }

    pub fn poll_video(&mut self) -> Result<bool> {
        let now = Instant::now();
        let mut changed = false;
        let mut more_frames = false;
        let mut acks = Vec::new();
        let mut resets = Vec::new();
        let mut presented = Vec::new();
        let mut failed = Vec::new();

        for (&id, stream) in &mut self.video {
            // A static page may never send another frame after its first keyframe.
            if stream.retry_at.is_some_and(|at| now >= at) {
                stream.retry_at = None;
                if stream.waiting_key && stream.worker.is_none() {
                    stream.last_reset = Some(now);
                    resets.push(id);
                }
            }
            let Some(worker) = &stream.worker else {
                continue;
            };
            let part = worker.part;
            let (ack_num, is_failed, err, raster, has_more) = {
                let mut out = worker.output.lock().unwrap();
                let ack_num = out.ack.take();
                let is_failed = out.failed;
                let err = out.error.take();
                let raster = if is_failed {
                    None
                } else {
                    out.rasters.pop_front()
                };
                let has_more = !is_failed && !out.rasters.is_empty();
                (ack_num, is_failed, err, raster, has_more)
            };
            if let Some(number) = ack_num
                && let Some(ack) = stream.ack_up_to(id, number)
            {
                acks.push(ack);
            }
            if is_failed {
                failed.push((id, stream.codec, err));
                continue;
            }
            if let Some(image) = raster
                && let Some(codec) = stream.codec
            {
                presented.push((id, image, stream.source, codec, part));
                more_frames |= has_more;
            }
        }

        self.send_video_acks(acks)?;

        for (id, image, source, codec, part) in presented {
            self.png_decodes.cancel(id);
            self.show_picture(id, Picture { image, source, bounds: Default::default(), codec: Some(codec), part });
            changed = true;
        }

        for id in resets {
            if self.is_browser_paused(id) {
                continue;
            }
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            if self.gpu.is_active(id) {
                continue;
            }
            self.connection
                .client
                .send(&json!({"type":"chromium_video_reset","session":id}))?;
        }

        for (id, codec, err) in failed {
            let message = err.unwrap_or_else(|| {
                codec.map_or_else(
                    || "Hardware video decoder failed".to_owned(),
                    |c| format!("Hardware {} decoder failed; negotiating fallback…", c.name()),
                )
            });
            if let Some(stream) = self.video.get_mut(&id) {
                stream.error = Some(message.clone());
            }
            self.browser_notice.insert(id, message);
            self.browser_info.insert(id);
            changed = true;
            if let Some(codec) = codec {
                self.reject_video(id, codec)?;
            } else if let Some(ack) = self.video.get_mut(&id).and_then(|s| s.drop_worker(id)) {
                self.send_video_ack(ack)?;
            }
        }

        if more_frames {
            let _ = self.video_wake.try_send(());
        }

        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    // Explicit imports: `use super::*` would shadow `#[test]` with `gpui::test`.
    use super::{Format, PngDecode, PngDecodes, Stream, decode_png, error_text, parse_android_decoder_probe, release, release_all};
    use graffitty_chromium_video::Codec;
    use std::collections::BTreeMap;
    use std::time::{Duration, Instant};

    #[test]
    fn a_decoder_that_never_starts_is_retried_twice_then_given_up() {
        let mut stream = Stream { waiting_key: false, ..Default::default() };
        let now = Instant::now();
        for (attempt, delay) in [(1, 250), (2, 500)] {
            let delay = Duration::from_millis(delay);
            assert_eq!(stream.start_failed(now, "No decoder"), Some(delay), "attempt {attempt}");
            assert_eq!(stream.retry_at, Some(now + delay));
            assert!(stream.waiting_key && stream.error.is_none(), "nothing is shown while it retries");
        }
        assert_eq!(stream.start_failed(now, "No decoder"), None);
        assert_eq!(stream.error.as_deref(), Some("No decoder"), "the reason is shown");
        assert_eq!((stream.start_failures, stream.retry_at), (0, None));
        assert!(stream.waiting_key);
        // The next codec has all its attempts.
        assert_eq!(stream.start_failed(now, "Busy"), Some(Duration::from_millis(250)));
    }

    #[test]
    fn only_video_needs_a_video_header() {
        use serde_json::json;
        for format in ["png", "error"] {
            // Neither has an epoch, a sequence or a size.
            let header = json!({"type": "chromium", "session": 7, "frame": 1, "format": format});
            assert!(!matches!(Format::of(&header), Format::Encoded(_) | Format::Unsupported(_)), "{format}");
            assert!(serde_json::from_value::<super::Header>(header).is_err());
        }
        assert_eq!(Format::of(&json!({"format": "hevc"})), Format::Encoded(Codec::Hevc));
        for (header, name) in [(json!({"format": "vp9"}), "vp9"), (json!({"format": "H264"}), "H264"), (json!({}), "unknown"), (json!({"format": 1}), "unknown")] {
            assert_eq!(Format::of(&header), Format::Unsupported(name.into()));
        }
        assert_eq!(error_text(&json!({"format": "error", "error": "Decoder unavailable"})), "Decoder unavailable");
        assert_eq!(error_text(&json!({"format": "error", "error": ""})), "Chromium video error");
    }

    #[test]
    fn missing_reference_burst_requests_one_reset_and_permits_a_later_retry() {
        let mut stream = Stream::default();
        let now = Instant::now();
        assert!(stream.request_reset(now));
        for i in 1..60 {
            assert!(!stream.request_reset(now + Duration::from_millis(i * 16)));
        }
        assert!(stream.request_reset(now + Duration::from_secs(1)));
        stream.release_decoder(1);
        assert!(stream.request_reset(now + Duration::from_secs(1)));
    }

    #[test]
    fn android_probe_parses_in_preference_order_and_deduplicates() {
        let parsed = parse_android_decoder_probe(
            "h264=c2.qti.avc.decoder\n\
             hevc=c2.qti.hevc.decoder\n\
             av1=c2.qti.av1.decoder\n\
             h264=c2.other.avc.decoder\n\
             invalid-line\n\
             vp9=c2.qti.vp9.decoder\n\
             hevc=\n",
        );
        assert_eq!(
            parsed,
            vec![
                (Codec::Av1, "c2.qti.av1.decoder".to_owned()),
                (Codec::Hevc, "c2.qti.hevc.decoder".to_owned()),
                (Codec::H264, "c2.qti.avc.decoder".to_owned()),
            ]
        );
    }

    #[test]
    fn release_and_release_all_flush_pending_acks() {
        let mut streams: BTreeMap<u64, Stream> = BTreeMap::new();
        let now = Instant::now();
        let mut s1 = Stream::default();
        s1.submitted = 5;
        s1.acknowledged = 3;
        s1.arrivals.insert(5, (now, 17));
        s1.waiting_key = false;
        s1.codec = Some(Codec::H264);
        s1.epoch = Some(7);
        assert!(s1.request_reset(now));
        s1.start_failures = 2;
        s1.retry_at = Some(now + Duration::from_secs(1));
        streams.insert(10, s1);

        let mut s2 = Stream::default();
        s2.submitted = 9;
        s2.acknowledged = 9;
        streams.insert(20, s2);

        let acks = release_all(&mut streams);
        assert_eq!(acks.len(), 1);
        assert_eq!(acks[0].session, 10);
        assert_eq!(acks[0].frame, 5);
        assert!(acks[0].held_ms >= 17);
        assert!(streams[&10].waiting_key);
        assert_eq!(streams[&10].start_failures, 0);
        assert!(streams[&10].retry_at.is_none());
        assert_eq!(streams[&10].codec, Some(Codec::H264));
        assert_eq!(streams[&10].epoch, Some(7));
        assert!(streams[&10].arrivals.is_empty());
        assert!(streams.get_mut(&10).unwrap().request_reset(now), "resume can request an IDR immediately");
        assert!(release_all(&mut streams).is_empty());

        streams.get_mut(&10).unwrap().submitted = 6;
        streams.get_mut(&10).unwrap().arrivals.insert(6, (now, 4));
        let single = release(&mut streams, 10).expect("should flush frame 6");
        assert_eq!(single.session, 10);
        assert_eq!(single.frame, 6);
        assert!(single.held_ms >= 4);
        assert!(!streams.contains_key(&10));
    }

    #[test]
    fn stream_acks_stay_monotonic_preserve_datagram_held_ms_and_prune_arrivals() {
        let mut stream = Stream::default();
        let now = Instant::now();
        stream.arrivals.insert(1, (now, 5));
        stream.arrivals.insert(3, (now, 25));
        stream.arrivals.insert(4, (now, 12));
        stream.submitted = 4;

        // Frame 0 is never acknowledged.
        assert_eq!(stream.ack_up_to(42, 0), None);
        assert_eq!(stream.acknowledged, 0);

        // Acking frame 3 reports its accumulated datagram held_ms and prunes <= 3 only.
        let ack3 = stream.ack_up_to(42, 3).expect("frame 3 should produce an ack");
        assert_eq!(ack3.session, 42);
        assert_eq!(ack3.frame, 3);
        assert!(ack3.held_ms >= 25);
        assert_eq!(stream.acknowledged, 3);
        assert!(!stream.arrivals.contains_key(&1));
        assert!(!stream.arrivals.contains_key(&3));
        assert!(stream.arrivals.contains_key(&4));

        // Duplicate or older frames do not emit redundant acks.
        assert_eq!(stream.ack_up_to(42, 3), None);
        assert_eq!(stream.ack_up_to(42, 2), None);

        // Dropping the worker flushes remaining submitted frame 4 and clears its arrival entry.
        let flushed = stream.drop_worker(42).expect("drop_worker must flush frame 4");
        assert_eq!(flushed.session, 42);
        assert_eq!(flushed.frame, 4);
        assert!(flushed.held_ms >= 12);
        assert!(stream.arrivals.is_empty());
        assert_eq!(stream.drop_worker(42), None);
    }

    fn png(width: u32) -> Vec<u8> {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(width, 8, image::Rgba([20, 80, 160, 255]))
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        bytes.into_inner()
    }

    #[test]
    fn a_png_replaces_the_picture_only_once_decoded() {
        let start = |(bytes, part): super::Encoded| {
            // Each test decode finishes when `finish` runs it.
            PngDecode { done: Default::default(), next: Some((bytes, part)), part, _task: gpui::Task::ready(()) }
        };
        let finish = |decodes: &mut PngDecodes, bytes: Vec<u8>| {
            let renderer = gpui::SvgRenderer::new(std::sync::Arc::new(()));
            *decodes.0[&7].done.lock().unwrap() = Some(decode_png(bytes, renderer));
        };
        // `start` parks its bytes in `next`; move them out as a real decode does.
        let started = |decodes: &mut PngDecodes| decodes.0.get_mut(&7).unwrap().next.take().unwrap().0;
        let widths = |decodes: &mut PngDecodes| {
            decodes.take_ready(start).iter().map(|(id, (image, part))| (*id, image.size(0).width.0, part.is_some())).collect::<Vec<_>>()
        };
        let mut decodes = PngDecodes::default();
        let part = graffitty_protocol::ChromiumRegion { x: 1., y: 2., width: 3., height: 4., page_width: 5, page_height: 6 };

        decodes.push_with(7, (png(16), None), start);
        let first = started(&mut decodes);
        assert!(widths(&mut decodes).is_empty(), "the old picture stays while decoding");
        // Only the newest PNG that arrived meanwhile is decoded next.
        decodes.push_with(7, (png(24), None), start);
        decodes.push_with(7, (png(32), Some(part)), start);
        finish(&mut decodes, first);
        assert_eq!(widths(&mut decodes), [(7, 16, false)]);
        let second = started(&mut decodes);
        finish(&mut decodes, second);
        assert_eq!(widths(&mut decodes), [(7, 32, true)]);
        assert!(decodes.0.is_empty());

        // A damaged PNG shows nothing new and does not block the next one.
        decodes.push_with(7, (b"broken".to_vec(), None), start);
        let broken = started(&mut decodes);
        finish(&mut decodes, broken);
        assert!(widths(&mut decodes).is_empty());
        decodes.push_with(7, (png(40), None), start);
        let next = started(&mut decodes);
        finish(&mut decodes, next);
        assert_eq!(widths(&mut decodes), [(7, 40, false)]);

        decodes.push_with(7, (png(48), None), start);
        decodes.cancel(7);
        assert!(widths(&mut decodes).is_empty(), "a cancelled PNG never appears");
    }
}
