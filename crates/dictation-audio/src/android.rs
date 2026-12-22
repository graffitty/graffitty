//! AAudio input uses the device capture clock instead of Godot's mixer buffer.
//! The stream stays alive until all samples through stop have been read, and
//! recovers from confirmed transient overruns or device disconnects.
#![cfg_attr(not(target_os = "android"), allow(dead_code))]
mod recovery;

use self::recovery::{Backend, Policy, RecoveringSource};
#[cfg(target_os = "android")]
use self::recovery::{
    AAUDIO_ERROR_DISCONNECTED, AAUDIO_OK, AAUDIO_STREAM_STATE_DISCONNECTED, OpenError, ReadStatus,
    Stream,
};
#[cfg(target_os = "android")]
use crate::{RATE, capture::Timestamp};
use crate::{
    Result,
    capture::{self, Control, Drain},
};
#[cfg(target_os = "android")]
use std::{ffi::c_void, ptr, time::Duration};
use std::{
    panic::AssertUnwindSafe,
    sync::{Arc, Mutex, mpsc},
    thread,
};

/// Request a 1-second capture FIFO (96 KB mono PCM16) so normal scheduler
/// jitter does not immediately trigger AAudio overruns.
#[cfg(target_os = "android")]
const BUFFER_CAPACITY_FRAMES: i32 = RATE as i32;

// Load on demand: input presets exist from Android 9, and Android 8 records
// with its default preset. Android 8 is the client's minimum.
#[cfg(target_os = "android")]
macro_rules! aaudio_api {
    ($(fn $name:ident($($arg:ident: $ty:ty),* $(,)?) $(-> $out:ty)?;)+
     $(optional fn $optional:ident($($optional_arg:ident: $optional_ty:ty),* $(,)?);)*) => {
        #[allow(non_snake_case)]
        struct Api {
            $($name: unsafe extern "C" fn($($ty),*) $(-> $out)?,)+
            $($optional: Option<unsafe extern "C" fn($($optional_ty),*)>,)*
            _library: libloading::Library,
        }
        impl Api {
            fn load() -> Result<Arc<Self>> {
                let library = unsafe { libloading::Library::new("libaaudio.so") }
                    .map_err(|_| "Native microphone capture is unavailable")?;
                Ok(Arc::new(Self {
                    $($name: *unsafe { library.get::<unsafe extern "C" fn($($ty),*) $(-> $out)?>(
                        concat!(stringify!($name), "\0").as_bytes()) }
                        .map_err(|_| "Native microphone capture is unavailable")?,)+
                    $($optional: unsafe { library.get::<unsafe extern "C" fn($($optional_ty),*)>(
                        concat!(stringify!($optional), "\0").as_bytes()) }.ok().map(|symbol| *symbol),)*
                    _library: library,
                }))
            }
        }
    }
}
#[cfg(target_os = "android")]
aaudio_api! {
    fn AAudio_createStreamBuilder(builder: *mut *mut c_void) -> i32;
    fn AAudioStreamBuilder_delete(builder: *mut c_void) -> i32;
    fn AAudioStreamBuilder_setDirection(builder: *mut c_void, direction: i32);
    fn AAudioStreamBuilder_setFormat(builder: *mut c_void, format: i32);
    fn AAudioStreamBuilder_setChannelCount(builder: *mut c_void, count: i32);
    fn AAudioStreamBuilder_setSampleRate(builder: *mut c_void, rate: i32);
    fn AAudioStreamBuilder_setBufferCapacityInFrames(builder: *mut c_void, frames: i32);
    fn AAudioStreamBuilder_openStream(builder: *mut c_void, stream: *mut *mut c_void) -> i32;
    fn AAudioStream_getSampleRate(stream: *mut c_void) -> i32;
    fn AAudioStream_getChannelCount(stream: *mut c_void) -> i32;
    fn AAudioStream_getFormat(stream: *mut c_void) -> i32;
    fn AAudioStream_getState(stream: *mut c_void) -> i32;
    fn AAudioStream_getXRunCount(stream: *mut c_void) -> i32;
    fn AAudioStream_requestStart(stream: *mut c_void) -> i32;
    fn AAudioStream_requestStop(stream: *mut c_void) -> i32;
    fn AAudioStream_close(stream: *mut c_void) -> i32;
    fn AAudioStream_read(
        stream: *mut c_void,
        buffer: *mut c_void,
        frames: i32,
        timeout: i64,
    ) -> i32;
    fn AAudioStream_getTimestamp(
        stream: *mut c_void,
        clock: i32,
        frame: *mut i64,
        nanos: *mut i64
    ) -> i32;
    optional fn AAudioStreamBuilder_setInputPreset(builder: *mut c_void, preset: i32);
}

#[cfg(target_os = "android")]
pub fn now() -> u64 {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // CLOCK_MONOTONIC is also the clock passed to AAudioStream_getTimestamp.
    unsafe {
        libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut time);
    }
    time.tv_sec as u64 * 1_000_000_000 + time.tv_nsec as u64
}

#[cfg(target_os = "android")]
pub fn available() -> bool {
    Api::load().is_ok()
}

#[cfg(target_os = "android")]
struct NativeStream {
    stream: *mut c_void,
    api: Arc<Api>,
}
// Ownership moves once to the capture worker; no stream methods run concurrently.
#[cfg(target_os = "android")]
unsafe impl Send for NativeStream {}
#[cfg(target_os = "android")]
impl Drop for NativeStream {
    fn drop(&mut self) {
        unsafe {
            (self.api.AAudioStream_requestStop)(self.stream);
            (self.api.AAudioStream_close)(self.stream);
        }
    }
}
#[cfg(target_os = "android")]
impl Stream for NativeStream {
    fn xrun_count(&self) -> i32 {
        unsafe { (self.api.AAudioStream_getXRunCount)(self.stream) }
    }

    fn read(&mut self, samples: &mut [i16]) -> ReadStatus {
        unsafe {
            let count = (self.api.AAudioStream_read)(
                self.stream,
                samples.as_mut_ptr().cast(),
                samples.len().min(i32::MAX as usize) as i32,
                0,
            );
            if count < 0 {
                let state = (self.api.AAudioStream_getState)(self.stream);
                ReadStatus::Error {
                    code: count,
                    state: Some(state),
                }
            } else if count == 0
                && (self.api.AAudioStream_getState)(self.stream)
                    == AAUDIO_STREAM_STATE_DISCONNECTED
            {
                ReadStatus::Error {
                    code: AAUDIO_ERROR_DISCONNECTED,
                    state: Some(AAUDIO_STREAM_STATE_DISCONNECTED),
                }
            } else {
                ReadStatus::Frames(count as usize)
            }
        }
    }

    fn timestamp(&self) -> Option<Timestamp> {
        let (mut frame, mut nanos) = (0, 0);
        let ok = unsafe {
            (self.api.AAudioStream_getTimestamp)(
                self.stream,
                libc::CLOCK_MONOTONIC,
                &mut frame,
                &mut nanos,
            )
        };
        (ok == AAUDIO_OK && frame >= 0 && nanos > 0).then_some(Timestamp {
            frame: frame as u64,
            nanos: nanos as u64,
        })
    }
}

#[cfg(target_os = "android")]
struct NativeBackend {
    api: Arc<Api>,
}
#[cfg(target_os = "android")]
impl NativeBackend {
    fn new(api: Arc<Api>) -> Self {
        Self { api }
    }
}
#[cfg(target_os = "android")]
impl Backend for NativeBackend {
    type Stream = NativeStream;

    fn now(&self) -> u64 {
        now()
    }

    fn sleep(&mut self, duration: Duration) {
        thread::sleep(duration);
    }

    fn open_and_start(&mut self) -> std::result::Result<Self::Stream, OpenError> {
        unsafe {
            let mut builder = ptr::null_mut();
            let created = (self.api.AAudio_createStreamBuilder)(&mut builder);
            if created != AAUDIO_OK || builder.is_null() {
                return Err(OpenError {
                    code: (created != AAUDIO_OK).then_some(created),
                    message: "Could not create microphone input".into(),
                });
            }
            (self.api.AAudioStreamBuilder_setDirection)(builder, 1); // INPUT
            (self.api.AAudioStreamBuilder_setFormat)(builder, 1); // PCM_I16
            (self.api.AAudioStreamBuilder_setChannelCount)(builder, 1);
            (self.api.AAudioStreamBuilder_setSampleRate)(builder, RATE as i32);
            if let Some(set_input_preset) = self.api.AAudioStreamBuilder_setInputPreset {
                set_input_preset(builder, 6); // VOICE_RECOGNITION
            }
            (self.api.AAudioStreamBuilder_setBufferCapacityInFrames)(
                builder,
                BUFFER_CAPACITY_FRAMES,
            );
            let mut stream = ptr::null_mut();
            let result = (self.api.AAudioStreamBuilder_openStream)(builder, &mut stream);
            (self.api.AAudioStreamBuilder_delete)(builder);
            if result != AAUDIO_OK || stream.is_null() {
                return Err(OpenError {
                    code: (result != AAUDIO_OK).then_some(result),
                    message: format!(
                        "Could not open microphone ({result}). Check microphone permission."
                    ),
                });
            }
            let native = NativeStream {
                stream,
                api: self.api.clone(),
            };
            if (self.api.AAudioStream_getSampleRate)(stream) != RATE as i32
                || (self.api.AAudioStream_getChannelCount)(stream) != 1
                || (self.api.AAudioStream_getFormat)(stream) != 1
            {
                return Err(OpenError {
                    code: None,
                    message: "Microphone could not provide mono 48 kHz PCM16".into(),
                });
            }
            let started = (self.api.AAudioStream_requestStart)(stream);
            if started != AAUDIO_OK {
                return Err(OpenError {
                    code: Some(started),
                    message: format!("Could not start microphone ({started})"),
                });
            }
            Ok(native)
        }
    }
}

pub struct Session {
    control: Arc<Control>,
    frames: mpsc::Receiver<Vec<i16>>,
    finished: Arc<Mutex<Option<Result<Option<Drain>>>>>,
}
pub struct Poll {
    pub samples: Vec<i16>,
    pub done: bool,
    pub error: Option<String>,
    pub drain: Option<Drain>,
}
impl Session {
    #[cfg(target_os = "android")]
    pub fn start() -> Result<Self> {
        let api = Api::load()?;
        let mut backend = NativeBackend::new(api);
        let stream = backend.open_and_start().map_err(|error| error.message)?;
        let started = backend.now();
        Self::start_with_stream(backend, stream, started, Policy::default())
    }

    fn start_with_stream<B>(
        backend: B,
        stream: B::Stream,
        started: u64,
        policy: Policy,
    ) -> Result<Self>
    where
        B: Backend + Send + 'static,
        B::Stream: Send + 'static,
    {
        let control = Arc::new(Control::default());
        let worker_control = control.clone();
        let mut source = RecoveringSource::new(backend, stream, worker_control.clone(), policy);
        let (tx, frames) = mpsc::sync_channel(100); // at most two seconds of PCM
        let finished = Arc::new(Mutex::new(None));
        let worker_finished = finished.clone();
        thread::Builder::new()
            .name("dictation-capture".into())
            .spawn(move || {
                // A panic must still publish completion, or the UI waits forever.
                let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
                    let result = capture::run(&mut source, started, &worker_control, |pcm| {
                        tx.try_send(pcm.to_vec()).map_err(|_| {
                            "Microphone capture queue is full. Review the transcript.".into()
                        })
                    });
                    drop(source); // close the microphone before making completion visible
                    result
                }))
                .unwrap_or_else(|_| Err("Microphone capture stopped unexpectedly".into()));
                *worker_finished.lock().unwrap() = Some(result);
            })
            .map_err(|_| "Could not start microphone worker")?;
        Ok(Self {
            control,
            frames,
            finished,
        })
    }

    #[cfg(target_os = "android")]
    pub fn stop(&self) {
        self.control.stop(now());
    }

    pub fn poll(&self) -> Poll {
        // Observe completion first, then drain the queue, so done cannot precede final PCM.
        let finished = self.finished.lock().unwrap();
        let done = finished.is_some();
        let error = finished
            .as_ref()
            .and_then(|result| result.as_ref().err())
            .cloned();
        let drain = finished
            .as_ref()
            .and_then(|result| result.as_ref().ok())
            .and_then(|drain| drain.clone());
        drop(finished);
        Poll {
            samples: self.frames.try_iter().flatten().collect(),
            done,
            error,
            drain,
        }
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.control.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::recovery::{
        AAUDIO_ERROR_DISCONNECTED, AAUDIO_STREAM_STATE_DISCONNECTED, OpenError, ReadStatus, Stream,
    };
    use super::*;
    use crate::capture::Timestamp;
    use std::{
        collections::VecDeque,
        sync::atomic::{AtomicBool, AtomicU64, Ordering},
        time::{Duration, Instant},
    };

    const SEC: u64 = 1_000_000_000;
    const MS: u64 = 1_000_000;

    enum StreamOp {
        Samples(usize, i16),
        Error(i32, Option<i32>),
    }

    struct WorkerStream {
        clock: Arc<AtomicU64>,
        closed: Arc<AtomicBool>,
        ops: VecDeque<StreamOp>,
        read_frames: u64,
        total_read_frames: Option<Arc<AtomicU64>>,
        last_read_nanos: Option<Arc<AtomicU64>>,
    }

    impl Drop for WorkerStream {
        fn drop(&mut self) {
            self.closed.store(true, Ordering::Release);
        }
    }

    impl Stream for WorkerStream {
        fn xrun_count(&self) -> i32 {
            0
        }

        fn read(&mut self, samples: &mut [i16]) -> ReadStatus {
            match self.ops.pop_front() {
                Some(StreamOp::Samples(count, value)) => {
                    let take = count.min(samples.len());
                    samples[..take].fill(value);
                    self.read_frames += take as u64;
                    let step = (take as u64) * SEC / crate::RATE as u64;
                    let after = self.clock.fetch_add(step, Ordering::AcqRel) + step;
                    if let Some(nanos) = &self.last_read_nanos {
                        nanos.store(after, Ordering::Release);
                    }
                    if let Some(total) = &self.total_read_frames {
                        total.store(self.read_frames, Ordering::Release);
                    }
                    ReadStatus::Frames(take)
                }
                Some(StreamOp::Error(code, state)) => ReadStatus::Error { code, state },
                None => ReadStatus::Frames(0),
            }
        }

        fn timestamp(&self) -> Option<Timestamp> {
            let nanos = self
                .last_read_nanos
                .as_ref()
                .map_or_else(|| self.clock.load(Ordering::Acquire), |n| n.load(Ordering::Acquire));
            Some(Timestamp {
                frame: self.read_frames,
                nanos,
            })
        }
    }

    struct WorkerBackend {
        clock: Arc<AtomicU64>,
        reopen_ops: Option<VecDeque<StreamOp>>,
        reopen_closed: Arc<AtomicBool>,
        reopened: Arc<AtomicBool>,
    }

    impl Backend for WorkerBackend {
        type Stream = WorkerStream;

        fn now(&self) -> u64 {
            self.clock.load(Ordering::Acquire)
        }

        fn sleep(&mut self, duration: Duration) {
            self.clock
                .fetch_add(duration.as_nanos() as u64, Ordering::AcqRel);
            thread::sleep(Duration::from_millis(1));
        }

        fn open_and_start(&mut self) -> std::result::Result<Self::Stream, OpenError> {
            let Some(ops) = self.reopen_ops.take() else {
                return Err(OpenError {
                    code: None,
                    message: "no replacement stream".into(),
                });
            };
            self.reopened.store(true, Ordering::Release);
            Ok(WorkerStream {
                clock: self.clock.clone(),
                closed: self.reopen_closed.clone(),
                ops,
                read_frames: 0,
                total_read_frames: None,
                last_read_nanos: None,
            })
        }
    }

    fn wait_until(mut ready: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while !ready() {
            assert!(Instant::now() < deadline, "capture worker did not finish");
            thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn session_recovers_from_disconnect_and_closes_streams_before_done() {
        let clock = Arc::new(AtomicU64::new(SEC));
        let first_closed = Arc::new(AtomicBool::new(false));
        let second_closed = Arc::new(AtomicBool::new(false));
        let reopened = Arc::new(AtomicBool::new(false));
        let stream = WorkerStream {
            clock: clock.clone(),
            closed: first_closed.clone(),
            ops: VecDeque::from([
                StreamOp::Samples(960, 7),
                StreamOp::Error(
                    AAUDIO_ERROR_DISCONNECTED,
                    Some(AAUDIO_STREAM_STATE_DISCONNECTED),
                ),
            ]),
            read_frames: 0,
            total_read_frames: None,
            last_read_nanos: None,
        };
        let backend = WorkerBackend {
            clock: clock.clone(),
            reopen_ops: Some(VecDeque::from([StreamOp::Samples(960, 9)])),
            reopen_closed: second_closed.clone(),
            reopened: reopened.clone(),
        };
        let session =
            Session::start_with_stream(backend, stream, SEC, Policy::default()).unwrap();

        let mut samples = Vec::new();
        wait_until(|| {
            samples.extend(session.poll().samples);
            reopened.load(Ordering::Acquire) && samples.len() >= 1920
        });
        assert!(first_closed.load(Ordering::Acquire));

        session.control.stop(clock.load(Ordering::Acquire));
        let mut final_poll = None;
        wait_until(|| {
            let poll = session.poll();
            samples.extend_from_slice(&poll.samples);
            if poll.done {
                final_poll = Some(poll);
                true
            } else {
                false
            }
        });
        let poll = final_poll.unwrap();
        assert!(second_closed.load(Ordering::Acquire));
        assert!(poll.error.is_none());
        assert_eq!(&samples[..960], &[7; 960]);
        assert_eq!(&samples[960..1920], &[9; 960]);
    }

    #[test]
    fn session_surfaces_fatal_read_error_and_closes_stream_before_done() {
        let clock = Arc::new(AtomicU64::new(SEC));
        let closed = Arc::new(AtomicBool::new(false));
        let stream = WorkerStream {
            clock: clock.clone(),
            closed: closed.clone(),
            ops: VecDeque::from([StreamOp::Error(-896, Some(4))]),
            read_frames: 0,
            total_read_frames: None,
            last_read_nanos: None,
        };
        let backend = WorkerBackend {
            clock,
            reopen_ops: None,
            reopen_closed: Arc::new(AtomicBool::new(false)),
            reopened: Arc::new(AtomicBool::new(false)),
        };
        let session =
            Session::start_with_stream(backend, stream, SEC, Policy::default()).unwrap();

        let mut final_poll = None;
        wait_until(|| {
            let poll = session.poll();
            if poll.done {
                final_poll = Some(poll);
                true
            } else {
                false
            }
        });
        let poll = final_poll.unwrap();
        assert!(closed.load(Ordering::Acquire));
        assert_eq!(poll.error.as_deref(), Some("Microphone input failed (-896)"));
    }

    #[test]
    fn session_double_stop_drains_promptly_and_live_opus_preserves_length_across_sessions() {
        let mut tested_partial_frame = false;
        for total_frames in [1440usize, 5760, 14400] {
            let clock = Arc::new(AtomicU64::new(SEC));
            let closed = Arc::new(AtomicBool::new(false));
            let read_frames = Arc::new(AtomicU64::new(0));
            let last_read_nanos = Arc::new(AtomicU64::new(SEC));
            let mut ops = VecDeque::new();
            let mut remaining = total_frames;
            let mut chunk_index = 0usize;
            while remaining > 0 {
                let take = remaining.min(crate::FRAME);
                let sample = if chunk_index % 2 == 0 { 1200 } else { -1200 };
                ops.push_back(StreamOp::Samples(take, sample));
                remaining -= take;
                chunk_index += 1;
            }
            let stream = WorkerStream {
                clock: clock.clone(),
                closed: closed.clone(),
                ops,
                read_frames: 0,
                total_read_frames: Some(read_frames.clone()),
                last_read_nanos: Some(last_read_nanos.clone()),
            };
            let backend = WorkerBackend {
                clock: clock.clone(),
                reopen_ops: None,
                reopen_closed: Arc::new(AtomicBool::new(false)),
                reopened: Arc::new(AtomicBool::new(false)),
            };
            let session =
                Session::start_with_stream(backend, stream, SEC, Policy::default()).unwrap();

            let expected_pre_stop = (total_frames / crate::FRAME) * crate::FRAME;
            let mut samples = Vec::new();
            wait_until(|| {
                let poll = session.poll();
                assert!(!poll.done, "capture remains active before stop");
                assert!(poll.error.is_none());
                samples.extend_from_slice(&poll.samples);
                samples.len() >= expected_pre_stop
                    && read_frames.load(Ordering::Acquire) >= total_frames as u64
            });

            // Double stop is idempotent: a later stop timestamp must not extend target_frames.
            let stop_at = last_read_nanos.load(Ordering::Acquire);
            session.control.stop(stop_at);
            session.control.stop(stop_at + 500 * MS);

            let mut final_poll = None;
            wait_until(|| {
                let poll = session.poll();
                samples.extend_from_slice(&poll.samples);
                if poll.done {
                    final_poll = Some(poll);
                    true
                } else {
                    false
                }
            });

            let poll = final_poll.unwrap();
            assert!(closed.load(Ordering::Acquire));
            assert!(poll.error.is_none(), "unexpected drain error: {:?}", poll.error);
            let drain = poll.drain.expect("completed capture reports drain metadata");
            assert_eq!(samples.len(), total_frames);
            assert_eq!(drain.delivered, total_frames as u64);
            assert_eq!(drain.target, total_frames as u64);
            assert!(drain.waited_ns < 500 * MS, "waited_ns={}", drain.waited_ns);
            if total_frames % crate::FRAME != 0 {
                tested_partial_frame = true;
            }

            let floats: Vec<f32> = samples.iter().map(|&s| f32::from(s) / 32768.0).collect();
            let mut encoder = crate::live::LiveEncoder::new().unwrap();
            let mut decoder = crate::live::LiveDecoder::new().unwrap();
            let mut decoded_bytes = 0usize;
            let chunks: Vec<&[f32]> = floats.chunks(4800).collect();
            for (index, chunk) in chunks.iter().enumerate() {
                let is_final = index + 1 == chunks.len();
                let encoded = encoder.encode(chunk, is_final).unwrap();
                if !encoded.is_empty() {
                    decoded_bytes += decoder.decode(&encoded).unwrap().len();
                }
            }
            assert!(decoder.finished());
            assert_eq!(decoded_bytes, samples.len() * 2);

            session.control.cancel();
            drop(session);
        }
        assert!(tested_partial_frame);
    }
}
