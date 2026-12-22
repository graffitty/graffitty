//! Bounded recovery for transient Android AAudio overruns and disconnects.
//!
//! Plain Rust so the recovery policy, error classification, interruptible
//! backoff, and capture-clock rebasing stay testable without `libaaudio.so`.
use crate::{
    RATE, Result,
    capture::{Control, Source, Timestamp},
};
use std::{collections::VecDeque, sync::Arc, time::Duration};

// AAudio result and stream-state values from NDK `aaudio/AAudio.h`.
pub const AAUDIO_OK: i32 = 0;
pub const AAUDIO_ERROR_DISCONNECTED: i32 = -899;
pub const AAUDIO_ERROR_INVALID_STATE: i32 = -895;
pub const AAUDIO_ERROR_UNAVAILABLE: i32 = -889;
pub const AAUDIO_ERROR_TIMEOUT: i32 = -885;
pub const AAUDIO_STREAM_STATE_DISCONNECTED: i32 = 13;

pub const OVERRUN_ERROR: &str =
    "Microphone capture could not keep up. Review the transcript.";

/// Error returned while opening or starting an AAudio stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenError {
    /// Raw AAudio result code when the failure came from an AAudio C call.
    pub code: Option<i32>,
    pub message: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadStatus {
    Frames(usize),
    Error { code: i32, state: Option<i32> },
}

pub trait Stream {
    fn xrun_count(&self) -> i32;
    fn read(&mut self, samples: &mut [i16]) -> ReadStatus;
    fn timestamp(&self) -> Option<Timestamp>;
}

pub trait Backend {
    type Stream: Stream;

    fn now(&self) -> u64;
    fn sleep(&mut self, duration: Duration);
    fn open_and_start(&mut self) -> std::result::Result<Self::Stream, OpenError>;
}

/// Only explicit AAudio device-disconnect events are recoverable by reopening.
pub fn is_disconnect_error(code: i32, state: Option<i32>) -> bool {
    code == AAUDIO_ERROR_DISCONNECTED
        || (code == AAUDIO_ERROR_INVALID_STATE
            && state == Some(AAUDIO_STREAM_STATE_DISCONNECTED))
}

/// Only transient route-transition failures justify retrying `open_and_start`.
pub fn is_retryable_reopen_error(error: &OpenError) -> bool {
    matches!(
        error.code,
        Some(
            AAUDIO_ERROR_DISCONNECTED
                | AAUDIO_ERROR_UNAVAILABLE
                | AAUDIO_ERROR_INVALID_STATE
                | AAUDIO_ERROR_TIMEOUT
        )
    )
}

#[derive(Clone, Debug)]
pub struct Policy {
    pub overrun_window_ns: u64,
    pub max_overruns_in_window: u32,
    pub max_session_overruns: u32,
    pub disconnect_window_ns: u64,
    pub max_disconnects_in_window: usize,
    pub max_session_disconnects: usize,
    pub reopen_backoffs_ms: &'static [u64],
    pub poll_step: Duration,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            overrun_window_ns: 10_000_000_000,
            max_overruns_in_window: 3,
            max_session_overruns: 8,
            disconnect_window_ns: 30_000_000_000,
            max_disconnects_in_window: 3,
            max_session_disconnects: 6,
            reopen_backoffs_ms: &[0, 50, 100, 200, 300],
            poll_step: Duration::from_millis(5),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WaitOutcome {
    Completed,
    Canceled,
    Stopping,
}

/// Wraps an Android capture backend to recover from confirmed transient
/// overruns and disconnects while preserving real fatal errors and prompt stop.
pub struct RecoveringSource<B: Backend> {
    backend: B,
    stream: Option<B::Stream>,
    control: Arc<Control>,
    policy: Policy,

    stream_xruns: i32,
    overrun_events: VecDeque<u64>,
    session_overruns: u32,

    disconnect_events: VecDeque<u64>,
    session_disconnects: usize,

    session_frames_read: u64,
    last_delivery: Option<u64>,
    frame_offset: i128,
    baseline_lag: Option<i128>,
    overrun_rebase_pending: bool,
}

impl<B: Backend> RecoveringSource<B> {
    pub fn new(backend: B, stream: B::Stream, control: Arc<Control>, policy: Policy) -> Self {
        Self {
            backend,
            stream: Some(stream),
            control,
            policy,
            stream_xruns: 0,
            overrun_events: VecDeque::new(),
            session_overruns: 0,
            disconnect_events: VecDeque::new(),
            session_disconnects: 0,
            session_frames_read: 0,
            last_delivery: None,
            frame_offset: 0,
            baseline_lag: None,
            overrun_rebase_pending: false,
        }
    }

    fn check_overruns(&mut self) -> Result<()> {
        let Some(xruns) = self.stream.as_ref().map(Stream::xrun_count) else {
            return Ok(());
        };
        if xruns <= self.stream_xruns {
            return Ok(());
        }
        let delta = (xruns - self.stream_xruns) as u32;
        self.stream_xruns = xruns;
        let now = self.backend.now();
        self.record_overrun(delta, now)?;
        self.overrun_rebase_pending = true;
        Ok(())
    }

    fn record_overrun(&mut self, delta: u32, now: u64) -> Result<()> {
        while self
            .overrun_events
            .front()
            .is_some_and(|&ts| now.saturating_sub(ts) >= self.policy.overrun_window_ns)
        {
            self.overrun_events.pop_front();
        }
        self.session_overruns = self.session_overruns.saturating_add(delta);
        let in_window = (self.overrun_events.len() as u64).saturating_add(delta as u64);
        if in_window > self.policy.max_overruns_in_window as u64
            || self.session_overruns > self.policy.max_session_overruns
        {
            return Err(OVERRUN_ERROR.into());
        }
        for _ in 0..delta {
            self.overrun_events.push_back(now);
        }
        Ok(())
    }

    fn record_disconnect(&mut self, now: u64) -> bool {
        while self
            .disconnect_events
            .front()
            .is_some_and(|&ts| now.saturating_sub(ts) >= self.policy.disconnect_window_ns)
        {
            self.disconnect_events.pop_front();
        }
        if self.disconnect_events.len() >= self.policy.max_disconnects_in_window
            || self.session_disconnects >= self.policy.max_session_disconnects
        {
            return false;
        }
        self.disconnect_events.push_back(now);
        self.session_disconnects += 1;
        true
    }

    fn sleep_interruptible(&mut self, total: Duration) -> WaitOutcome {
        if self.control.is_canceled() {
            return WaitOutcome::Canceled;
        }
        if self.control.is_stopping() {
            return WaitOutcome::Stopping;
        }
        let mut remaining = total;
        let step_cap = self.policy.poll_step.max(Duration::from_millis(1));
        while !remaining.is_zero() {
            let step = remaining.min(step_cap);
            self.backend.sleep(step);
            remaining = remaining.saturating_sub(step);
            if self.control.is_canceled() {
                return WaitOutcome::Canceled;
            }
            if self.control.is_stopping() {
                return WaitOutcome::Stopping;
            }
        }
        WaitOutcome::Completed
    }

    // A release during a route gap ends the recording at the last real sample.
    // Never substitute that boundary for a release before the disconnect.
    fn stop_in_gap(&self, since: u64, code: i32) -> Result<usize> {
        if self.session_frames_read > 0 && self.control.stop_time().is_some_and(|at| at >= since) {
            return Ok(0);
        }
        Err(format!("Microphone input failed ({code})"))
    }

    fn recover_disconnect(&mut self, code: i32) -> Result<usize> {
        if self.control.is_canceled() {
            self.stream = None;
            return Ok(0);
        }
        if self.control.is_stopping() {
            self.stream = None;
            return Err(format!("Microphone input failed ({code})"));
        }
        let now = self.backend.now();
        if !self.record_disconnect(now) {
            self.stream = None;
            return Err(format!("Microphone input failed ({code})"));
        }
        // Close the disconnected stream before opening its replacement.
        self.stream = None;
        let mut last_error: Option<String> = None;
        for &delay_ms in self.policy.reopen_backoffs_ms {
            match self.sleep_interruptible(Duration::from_millis(delay_ms)) {
                WaitOutcome::Canceled => return Ok(0),
                WaitOutcome::Stopping => return self.stop_in_gap(now, code),
                WaitOutcome::Completed => {}
            }
            let opened = self.backend.open_and_start();
            if self.control.is_canceled() {
                return Ok(0);
            }
            if self.control.is_stopping() {
                drop(opened);
                return self.stop_in_gap(now, code);
            }
            match opened {
                Ok(stream) => {
                    self.stream = Some(stream);
                    self.stream_xruns = 0;
                    self.last_delivery = Some(self.backend.now());
                    self.frame_offset = self.session_frames_read as i128;
                    self.baseline_lag = None;
                    self.overrun_rebase_pending = false;
                    return Ok(0);
                }
                Err(error) => {
                    let retryable = is_retryable_reopen_error(&error);
                    last_error = Some(error.message);
                    if !retryable {
                        return Err(last_error.unwrap());
                    }
                }
            }
        }
        Err(last_error.unwrap_or_else(|| format!("Microphone input failed ({code})")))
    }

    fn translate_timestamp(&self, raw: Timestamp) -> Timestamp {
        Timestamp {
            frame: (raw.frame as i128 + self.frame_offset).max(0) as u64,
            nanos: raw.nanos,
        }
    }

    fn observe_empty_read(&mut self) {
        let Some(raw) = self.stream.as_ref().and_then(Stream::timestamp) else {
            return;
        };
        let now = self.backend.now();
        let projected_session_frame = project_frame_at(raw, now) + self.frame_offset;
        let lag = projected_session_frame - self.session_frames_read as i128;
        if self.overrun_rebase_pending {
            let baseline = self.baseline_lag.unwrap_or(0);
            let excess = lag - baseline;
            if excess > 0 {
                self.frame_offset -= excess;
            }
            self.overrun_rebase_pending = false;
        } else if self.baseline_lag.is_none() {
            self.baseline_lag = Some(lag.clamp(0, RATE as i128));
        }
    }
}

fn project_frame_at(stamp: Timestamp, at: u64) -> i128 {
    stamp.frame as i128
        + ((at as i128 - stamp.nanos as i128) * RATE as i128).div_euclid(1_000_000_000)
}

impl<B: Backend> Source for RecoveringSource<B> {
    fn now(&self) -> u64 {
        self.backend.now()
    }

    fn read(&mut self, samples: &mut [i16]) -> Result<usize> {
        if self.control.is_canceled() {
            return Ok(0);
        }
        self.check_overruns()?;
        let status = {
            let Some(stream) = self.stream.as_mut() else {
                return Err("Microphone input stream is closed".into());
            };
            stream.read(samples)
        };
        match status {
            ReadStatus::Frames(count) => {
                if count > samples.len() {
                    return Err("Microphone returned an invalid frame size".into());
                }
                self.session_frames_read += count as u64;
                // Some AAudio paths increment xrun count inside AAudioStream_read.
                self.check_overruns()?;
                if count > 0 {
                    // Even silent PCM is a delivery. Only a stalled device
                    // returns no frames at all for the entire interval.
                    self.last_delivery = Some(self.backend.now());
                } else {
                    self.observe_empty_read();
                    if !self.control.is_stopping()
                        && self.last_delivery.is_some_and(|last| {
                            self.backend.now().saturating_sub(last) >= 5_000_000_000
                        })
                    {
                        return self.recover_disconnect(AAUDIO_ERROR_TIMEOUT);
                    }
                }
                Ok(count)
            }
            ReadStatus::Error { code, state } => {
                if self.control.is_canceled() {
                    return Ok(0);
                }
                if is_disconnect_error(code, state) {
                    self.recover_disconnect(code)
                } else {
                    Err(format!("Microphone input failed ({code})"))
                }
            }
        }
    }

    fn timestamp(&self) -> Option<Timestamp> {
        if self.stream.is_none() {
            // No capture clock ticks while the old route is closed.
            return Some(Timestamp {
                frame: self.session_frames_read,
                nanos: self.control.stop_time()?,
            });
        }
        if self.overrun_rebase_pending {
            return None;
        }
        let raw = self.stream.as_ref()?.timestamp()?;
        Some(self.translate_timestamp(raw))
    }

    fn idle(&mut self) {
        if self.control.is_canceled() {
            return;
        }
        self.backend.sleep(self.policy.poll_step);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture;
    use std::sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    };

    const AAUDIO_ERROR_ILLEGAL_ARGUMENT: i32 = -898;
    const AAUDIO_ERROR_INTERNAL: i32 = -896;
    const AAUDIO_ERROR_INVALID_HANDLE: i32 = -892;
    const AAUDIO_ERROR_UNIMPLEMENTED: i32 = -890;
    const AAUDIO_ERROR_NO_MEMORY: i32 = -887;
    const AAUDIO_ERROR_WOULD_BLOCK: i32 = -884;
    const AAUDIO_ERROR_INVALID_FORMAT: i32 = -883;
    const AAUDIO_ERROR_NO_SERVICE: i32 = -881;
    const AAUDIO_ERROR_INVALID_RATE: i32 = -880;
    const AAUDIO_STREAM_STATE_STARTED: i32 = 4;

    const SEC: u64 = 1_000_000_000;
    const MS: u64 = 1_000_000;

    #[derive(Clone, Debug, PartialEq, Eq)]
    enum Event {
        Closed(usize),
        OpenAttempt(usize),
        Opened(usize),
    }

    enum Step {
        /// Deliver `count` samples with `value`, optionally setting clock/xrun/dropped-frame drift.
        Samples {
            count: usize,
            value: i16,
            advance_ns: u64,
            xrun_delta_before: i32,
            xrun_delta_during: i32,
            hw_jump_frames: u64,
            stop_at_after: Option<u64>,
        },
        /// Return an empty read, advancing hardware timestamp if configured.
        Empty {
            advance_ns: u64,
            stop_at_after: Option<u64>,
        },
        /// Return a read error.
        Error {
            code: i32,
            state: Option<i32>,
        },
    }

    struct FakeStream {
        id: usize,
        clock: Arc<AtomicU64>,
        events: Arc<Mutex<Vec<Event>>>,
        control: Arc<Control>,
        steps: VecDeque<Step>,
        xruns: i32,
        stream_read: u64,
        hw_offset_frames: u64,
        dma_lag_frames: u64,
        pending_samples: VecDeque<i16>,
        has_timestamp: bool,
    }

    impl FakeStream {
        fn new(
            id: usize,
            clock: Arc<AtomicU64>,
            events: Arc<Mutex<Vec<Event>>>,
            control: Arc<Control>,
            steps: Vec<Step>,
        ) -> Self {
            Self {
                id,
                clock,
                events,
                control,
                steps: steps.into(),
                xruns: 0,
                stream_read: 0,
                hw_offset_frames: 0,
                dma_lag_frames: 480,
                pending_samples: VecDeque::new(),
                has_timestamp: true,
            }
        }
    }

    impl Drop for FakeStream {
        fn drop(&mut self) {
            self.events.lock().unwrap().push(Event::Closed(self.id));
        }
    }

    impl Stream for FakeStream {
        fn xrun_count(&self) -> i32 {
            self.xruns
        }

        fn read(&mut self, samples: &mut [i16]) -> ReadStatus {
            if !self.pending_samples.is_empty() {
                let count = samples.len().min(self.pending_samples.len());
                for slot in &mut samples[..count] {
                    *slot = self.pending_samples.pop_front().unwrap();
                }
                self.stream_read += count as u64;
                return ReadStatus::Frames(count);
            }
            let Some(step) = self.steps.pop_front() else {
                return ReadStatus::Frames(0);
            };
            match step {
                Step::Samples {
                    count,
                    value,
                    advance_ns,
                    xrun_delta_before,
                    xrun_delta_during,
                    hw_jump_frames,
                    stop_at_after,
                } => {
                    self.clock.fetch_add(advance_ns, Ordering::AcqRel);
                    self.xruns += xrun_delta_before;
                    self.hw_offset_frames += hw_jump_frames;
                    self.pending_samples.extend(std::iter::repeat_n(value, count));
                    let take = samples.len().min(self.pending_samples.len());
                    for slot in &mut samples[..take] {
                        *slot = self.pending_samples.pop_front().unwrap();
                    }
                    self.stream_read += take as u64;
                    self.xruns += xrun_delta_during;
                    if let Some(at) = stop_at_after {
                        self.control.stop(at);
                    }
                    ReadStatus::Frames(take)
                }
                Step::Empty {
                    advance_ns,
                    stop_at_after,
                } => {
                    self.clock.fetch_add(advance_ns, Ordering::AcqRel);
                    if let Some(at) = stop_at_after {
                        self.control.stop(at);
                    }
                    ReadStatus::Frames(0)
                }
                Step::Error { code, state } => ReadStatus::Error { code, state },
            }
        }

        fn timestamp(&self) -> Option<Timestamp> {
            self.has_timestamp.then(|| Timestamp {
                frame: self.stream_read
                    + self.pending_samples.len() as u64
                    + self.hw_offset_frames
                    + self.dma_lag_frames,
                nanos: self.clock.load(Ordering::Acquire),
            })
        }
    }

    enum OpenPlan {
        Ok(Vec<Step>),
        Err(OpenError),
    }

    struct FakeBackend {
        clock: Arc<AtomicU64>,
        events: Arc<Mutex<Vec<Event>>>,
        control: Arc<Control>,
        reopens: VecDeque<OpenPlan>,
        next_id: usize,
        open_attempts: usize,
        slept_ns: u64,
        on_open: Option<fn(&Control)>,
        on_sleep: Option<Box<dyn FnMut(u64, &Control) + Send>>,
    }

    impl FakeBackend {
        fn new(
            clock: Arc<AtomicU64>,
            events: Arc<Mutex<Vec<Event>>>,
            control: Arc<Control>,
            reopens: Vec<OpenPlan>,
        ) -> Self {
            Self {
                clock,
                events,
                control,
                reopens: reopens.into(),
                next_id: 1,
                open_attempts: 0,
                slept_ns: 0,
                on_open: None,
                on_sleep: None,
            }
        }
    }

    impl Backend for FakeBackend {
        type Stream = FakeStream;

        fn now(&self) -> u64 {
            self.clock.load(Ordering::Acquire)
        }

        fn sleep(&mut self, duration: Duration) {
            let ns = duration.as_nanos() as u64;
            self.clock.fetch_add(ns, Ordering::AcqRel);
            self.slept_ns += ns;
            if let Some(hook) = self.on_sleep.as_mut() {
                hook(self.slept_ns, &self.control);
            }
        }

        fn open_and_start(&mut self) -> std::result::Result<Self::Stream, OpenError> {
            self.open_attempts += 1;
            if let Some(hook) = self.on_open {
                hook(&self.control);
            }
            self.events
                .lock()
                .unwrap()
                .push(Event::OpenAttempt(self.open_attempts));
            match self.reopens.pop_front() {
                Some(OpenPlan::Ok(steps)) => {
                    let id = self.next_id;
                    self.next_id += 1;
                    self.events.lock().unwrap().push(Event::Opened(id));
                    Ok(FakeStream::new(
                        id,
                        self.clock.clone(),
                        self.events.clone(),
                        self.control.clone(),
                        steps,
                    ))
                }
                Some(OpenPlan::Err(error)) => Err(error),
                None => Err(OpenError {
                    code: Some(AAUDIO_ERROR_UNAVAILABLE),
                    message: "Could not open microphone (-889). Check microphone permission.".into(),
                }),
            }
        }
    }

    fn setup(
        initial_steps: Vec<Step>,
        reopens: Vec<OpenPlan>,
        policy: Policy,
    ) -> (
        RecoveringSource<FakeBackend>,
        Arc<Control>,
        Arc<AtomicU64>,
        Arc<Mutex<Vec<Event>>>,
    ) {
        let clock = Arc::new(AtomicU64::new(SEC));
        let events = Arc::new(Mutex::new(Vec::new()));
        let control = Arc::new(Control::default());
        let stream = FakeStream::new(
            0,
            clock.clone(),
            events.clone(),
            control.clone(),
            initial_steps,
        );
        let backend = FakeBackend::new(clock.clone(), events.clone(), control.clone(), reopens);
        let source = RecoveringSource::new(backend, stream, control.clone(), policy);
        (source, control, clock, events)
    }

    #[test]
    fn transient_overrun_recovers_and_rebases_timestamp_for_clean_stop() {
        let (mut source, control, _, _) = setup(
            vec![
                // Healthy stream establishes baseline DMA lag (480 frames).
                Step::Samples {
                    count: 1920,
                    value: 11,
                    advance_ns: 40 * MS,
                    xrun_delta_before: 0,
                    xrun_delta_during: 0,
                    hw_jump_frames: 0,
                    stop_at_after: None,
                },
                Step::Empty {
                    advance_ns: 0,
                    stop_at_after: None,
                },
                // Transient overrun drops 10,000 hardware frames and increments xrun by 1.
                Step::Samples {
                    count: 1920,
                    value: 22,
                    advance_ns: 300 * MS,
                    xrun_delta_before: 0,
                    xrun_delta_during: 1,
                    hw_jump_frames: 10_000,
                    stop_at_after: None,
                },
                // Buffer drains empty -> triggers timestamp rebase.
                Step::Empty {
                    advance_ns: 0,
                    stop_at_after: None,
                },
                // Recording continues normally, then stops with 480 tail frames to drain.
                Step::Samples {
                    count: 960,
                    value: 33,
                    advance_ns: 20 * MS,
                    xrun_delta_before: 0,
                    xrun_delta_during: 0,
                    hw_jump_frames: 0,
                    stop_at_after: Some(SEC + 370 * MS),
                },
                Step::Samples {
                    count: 720,
                    value: 44,
                    advance_ns: 10 * MS,
                    xrun_delta_before: 0,
                    xrun_delta_during: 0,
                    hw_jump_frames: 0,
                    stop_at_after: None,
                },
            ],
            vec![],
            Policy::default(),
        );
        let mut output = Vec::new();
        let drain = capture::run(&mut source, SEC, &control, |pcm| {
            output.extend_from_slice(pcm);
            Ok(())
        })
        .unwrap()
        .unwrap();
        assert!(drain.timestamped);
        assert_eq!(drain.delivered, drain.target);
        assert_eq!(output.len() as u64, drain.delivered);
        assert!(output.contains(&11));
        assert!(output.contains(&22));
        assert!(output.contains(&33));
        assert!(output.contains(&44));
    }

    #[test]
    fn multiple_spaced_overruns_recover_across_long_recording() {
        let mut steps = vec![
            Step::Samples {
                count: 960,
                value: 7,
                advance_ns: 20 * MS,
                xrun_delta_before: 0,
                xrun_delta_during: 0,
                hw_jump_frames: 0,
                stop_at_after: None,
            },
            Step::Empty {
                advance_ns: 0,
                stop_at_after: None,
            },
        ];
        // Four isolated overruns spaced 12 seconds apart (> 10 s window, <= 8 session cap).
        for i in 0..4 {
            steps.push(Step::Samples {
                count: 960,
                value: 10 + i as i16,
                advance_ns: 12 * SEC,
                xrun_delta_before: 0,
                xrun_delta_during: 1,
                hw_jump_frames: 4800,
                stop_at_after: None,
            });
            steps.push(Step::Empty {
                advance_ns: 0,
                stop_at_after: None,
            });
        }
        // Final frames and stop.
        steps.push(Step::Samples {
            count: 960,
            value: 99,
            advance_ns: 20 * MS,
            xrun_delta_before: 0,
            xrun_delta_during: 0,
            hw_jump_frames: 0,
            stop_at_after: Some(SEC + 48 * SEC + 75 * MS),
        });
        steps.push(Step::Samples {
            count: 960,
            value: 100,
            advance_ns: 20 * MS,
            xrun_delta_before: 0,
            xrun_delta_during: 0,
            hw_jump_frames: 0,
            stop_at_after: None,
        });

        let (mut source, control, _, _) = setup(steps, vec![], Policy::default());
        let drain = capture::run(&mut source, SEC, &control, |_| Ok(()))
            .unwrap()
            .unwrap();
        assert!(drain.timestamped);
        assert_eq!(drain.delivered, drain.target);
        assert_eq!(source.session_overruns, 4);
    }

    #[test]
    fn sustained_overruns_in_window_and_burst_jumps_fail_with_keep_up_error() {
        // 4 overruns within the 10-second window must fail on the 4th.
        let mut steps = Vec::new();
        for _ in 0..4 {
            steps.push(Step::Samples {
                count: 960,
                value: 5,
                advance_ns: SEC,
                xrun_delta_before: 0,
                xrun_delta_during: 1,
                hw_jump_frames: 480,
                stop_at_after: None,
            });
        }
        let (mut source, control, _, _) = setup(steps, vec![], Policy::default());
        let error = capture::run(&mut source, SEC, &control, |_| Ok(())).unwrap_err();
        assert_eq!(error, OVERRUN_ERROR);

        // A single large burst overrun jump (delta = 4 > max_overruns_in_window = 3) fails immediately.
        let (mut source, control, _, _) = setup(
            vec![Step::Samples {
                count: 960,
                value: 5,
                advance_ns: 500 * MS,
                xrun_delta_before: 4,
                xrun_delta_during: 0,
                hw_jump_frames: 24_000,
                stop_at_after: None,
            }],
            vec![],
            Policy::default(),
        );
        let error = capture::run(&mut source, SEC, &control, |_| Ok(())).unwrap_err();
        assert_eq!(error, OVERRUN_ERROR);
    }

    #[test]
    fn excessive_session_overruns_fail_even_when_spaced_apart() {
        let mut steps = Vec::new();
        for _ in 0..9 {
            steps.push(Step::Samples {
                count: 960,
                value: 5,
                advance_ns: 15 * SEC,
                xrun_delta_before: 0,
                xrun_delta_during: 1,
                hw_jump_frames: 480,
                stop_at_after: None,
            });
        }
        let (mut source, control, _, _) = setup(steps, vec![], Policy::default());
        let error = capture::run(&mut source, SEC, &control, |_| Ok(())).unwrap_err();
        assert_eq!(error, OVERRUN_ERROR);
    }

    #[test]
    fn transient_disconnect_closes_old_stream_reopens_and_aligns_timestamp() {
        let (mut source, control, _, events) = setup(
            vec![
                Step::Samples {
                    count: 1920,
                    value: 15,
                    advance_ns: 40 * MS,
                    xrun_delta_before: 0,
                    xrun_delta_during: 0,
                    hw_jump_frames: 0,
                    stop_at_after: None,
                },
                Step::Error {
                    code: AAUDIO_ERROR_DISCONNECTED,
                    state: Some(AAUDIO_STREAM_STATE_DISCONNECTED),
                },
            ],
            vec![
                // First reopen transiently fails during route switch.
                OpenPlan::Err(OpenError {
                    code: Some(AAUDIO_ERROR_UNAVAILABLE),
                    message: "Could not open microphone (-889). Check microphone permission.".into(),
                }),
                // Second reopen succeeds with a fresh stream whose raw frame counter starts at 0.
                OpenPlan::Ok(vec![
                    Step::Samples {
                        count: 1920,
                        value: 25,
                        advance_ns: 40 * MS,
                        xrun_delta_before: 0,
                        xrun_delta_during: 0,
                        hw_jump_frames: 0,
                        // Stop exactly at current clock (after 50ms backoff + 5ms idle + 80ms audio).
                        stop_at_after: Some(SEC + 135 * MS),
                    },
                    // Tail audio buffered on the new stream (480 frames).
                    Step::Samples {
                        count: 960,
                        value: 35,
                        advance_ns: 20 * MS,
                        xrun_delta_before: 0,
                        xrun_delta_during: 0,
                        hw_jump_frames: 0,
                        stop_at_after: None,
                    },
                ]),
            ],
            Policy::default(),
        );

        let mut output = Vec::new();
        let drain = capture::run(&mut source, SEC, &control, |pcm| {
            output.extend_from_slice(pcm);
            Ok(())
        })
        .unwrap()
        .unwrap();

        assert!(drain.timestamped);
        assert_eq!(drain.delivered, drain.target);
        assert_eq!(drain.delivered, 1920 + 1920 + 480);
        assert_eq!(&output[..1920], &[15; 1920]);
        assert_eq!(&output[1920..3840], &[25; 1920]);
        assert_eq!(&output[3840..], &[35; 480]);

        let events = events.lock().unwrap();
        assert_eq!(
            &*events,
            &[
                Event::Closed(0),
                Event::OpenAttempt(1),
                Event::OpenAttempt(2),
                Event::Opened(1),
            ]
        );
    }

    #[test]
    fn invalid_state_recovers_only_when_stream_state_is_disconnected() {
        // INVALID_STATE + STREAM_STATE_DISCONNECTED is a confirmed disconnect.
        let (mut source, control, _, _) = setup(
            vec![
                Step::Samples {
                    count: 960,
                    value: 9,
                    advance_ns: 20 * MS,
                    xrun_delta_before: 0,
                    xrun_delta_during: 0,
                    hw_jump_frames: 0,
                    stop_at_after: None,
                },
                Step::Error {
                    code: AAUDIO_ERROR_INVALID_STATE,
                    state: Some(AAUDIO_STREAM_STATE_DISCONNECTED),
                },
            ],
            vec![OpenPlan::Ok(vec![
                Step::Samples {
                    count: 960,
                    value: 19,
                    advance_ns: 20 * MS,
                    xrun_delta_before: 0,
                    xrun_delta_during: 0,
                    hw_jump_frames: 0,
                    stop_at_after: Some(SEC + 45 * MS),
                },
                Step::Samples {
                    count: 960,
                    value: 29,
                    advance_ns: 20 * MS,
                    xrun_delta_before: 0,
                    xrun_delta_during: 0,
                    hw_jump_frames: 0,
                    stop_at_after: None,
                },
            ])],
            Policy::default(),
        );
        let drain = capture::run(&mut source, SEC, &control, |_| Ok(()))
            .unwrap()
            .unwrap();
        assert_eq!(drain.delivered, 960 + 960 + 480);

        // INVALID_STATE with a non-disconnected state stays a fatal error with zero reopens.
        let (mut source, control, _, _) = setup(
            vec![Step::Error {
                code: AAUDIO_ERROR_INVALID_STATE,
                state: Some(AAUDIO_STREAM_STATE_STARTED),
            }],
            vec![OpenPlan::Ok(vec![])],
            Policy::default(),
        );
        let error = capture::run(&mut source, SEC, &control, |_| Ok(())).unwrap_err();
        assert_eq!(error, "Microphone input failed (-895)");
        assert_eq!(source.backend.open_attempts, 0);
        assert_eq!(source.backend.slept_ns, 0);
    }

    #[test]
    fn fatal_read_errors_fail_immediately_without_reopening() {
        for code in [
            AAUDIO_ERROR_ILLEGAL_ARGUMENT,
            AAUDIO_ERROR_INTERNAL,
            AAUDIO_ERROR_INVALID_HANDLE,
            AAUDIO_ERROR_UNIMPLEMENTED,
            AAUDIO_ERROR_UNAVAILABLE,
            AAUDIO_ERROR_NO_MEMORY,
            AAUDIO_ERROR_TIMEOUT,
            AAUDIO_ERROR_WOULD_BLOCK,
            AAUDIO_ERROR_INVALID_FORMAT,
            AAUDIO_ERROR_NO_SERVICE,
            AAUDIO_ERROR_INVALID_RATE,
        ] {
            let (mut source, control, _, _) = setup(
                vec![Step::Error {
                    code,
                    state: Some(AAUDIO_STREAM_STATE_STARTED),
                }],
                vec![OpenPlan::Ok(vec![])],
                Policy::default(),
            );
            let error = capture::run(&mut source, SEC, &control, |_| Ok(())).unwrap_err();
            assert_eq!(error, format!("Microphone input failed ({code})"));
            assert_eq!(source.backend.open_attempts, 0, "code {code} must not reopen");
            assert_eq!(source.backend.slept_ns, 0, "code {code} must not sleep");
        }
    }

    #[test]
    fn non_retryable_reopen_error_fails_immediately_without_backoff() {
        for open_error in [
            OpenError {
                code: Some(AAUDIO_ERROR_INVALID_FORMAT),
                message: "Could not open microphone (-883). Check microphone permission.".into(),
            },
            OpenError {
                code: Some(AAUDIO_ERROR_NO_MEMORY),
                message: "Could not open microphone (-887). Check microphone permission.".into(),
            },
            OpenError {
                code: None,
                message: "Microphone could not provide mono 48 kHz PCM16".into(),
            },
        ] {
            let expected = open_error.message.clone();
            let (mut source, control, _, _) = setup(
                vec![Step::Error {
                    code: AAUDIO_ERROR_DISCONNECTED,
                    state: Some(AAUDIO_STREAM_STATE_DISCONNECTED),
                }],
                vec![OpenPlan::Err(open_error)],
                Policy::default(),
            );
            let error = capture::run(&mut source, SEC, &control, |_| Ok(())).unwrap_err();
            assert_eq!(error, expected);
            assert_eq!(source.backend.open_attempts, 1);
            assert_eq!(source.backend.slept_ns, 0);
        }
    }

    #[test]
    fn exhausted_reopen_retries_and_flapping_disconnects_fail_promptly() {
        // All reopen attempts fail with UNAVAILABLE -> fails after bounded attempts.
        let policy = Policy::default();
        let expected_attempts = policy.reopen_backoffs_ms.len();
        let expected_sleep_ns: u64 = policy.reopen_backoffs_ms.iter().sum::<u64>() * MS;
        let (mut source, control, _, _) = setup(
            vec![Step::Error {
                code: AAUDIO_ERROR_DISCONNECTED,
                state: Some(AAUDIO_STREAM_STATE_DISCONNECTED),
            }],
            vec![],
            policy,
        );
        let error = capture::run(&mut source, SEC, &control, |_| Ok(())).unwrap_err();
        assert_eq!(
            error,
            "Could not open microphone (-889). Check microphone permission."
        );
        assert_eq!(source.backend.open_attempts, expected_attempts);
        assert_eq!(source.backend.slept_ns, expected_sleep_ns);

        // 4 disconnects within the 30-second window must fail on the 4th without another reopen.
        let disconnect = || {
            vec![
                Step::Samples {
                    count: 960,
                    value: 3,
                    advance_ns: SEC,
                    xrun_delta_before: 0,
                    xrun_delta_during: 0,
                    hw_jump_frames: 0,
                    stop_at_after: None,
                },
                Step::Error {
                    code: AAUDIO_ERROR_DISCONNECTED,
                    state: Some(AAUDIO_STREAM_STATE_DISCONNECTED),
                },
            ]
        };
        let (mut source, control, _, _) = setup(
            disconnect(),
            vec![
                OpenPlan::Ok(disconnect()),
                OpenPlan::Ok(disconnect()),
                OpenPlan::Ok(disconnect()),
                OpenPlan::Ok(vec![]),
            ],
            Policy::default(),
        );
        let error = capture::run(&mut source, SEC, &control, |_| Ok(())).unwrap_err();
        assert_eq!(error, "Microphone input failed (-899)");
        assert_eq!(source.backend.open_attempts, 3);

        // 7 disconnects spaced outside the 30-second window must still fail on the 7th session cap.
        let spaced_disconnect = || {
            vec![
                Step::Samples {
                    count: 960,
                    value: 4,
                    advance_ns: 35 * SEC,
                    xrun_delta_before: 0,
                    xrun_delta_during: 0,
                    hw_jump_frames: 0,
                    stop_at_after: None,
                },
                Step::Error {
                    code: AAUDIO_ERROR_DISCONNECTED,
                    state: Some(AAUDIO_STREAM_STATE_DISCONNECTED),
                },
            ]
        };
        let (mut source, control, _, _) = setup(
            spaced_disconnect(),
            (0..7).map(|_| OpenPlan::Ok(spaced_disconnect())).collect(),
            Policy::default(),
        );
        let error = capture::run(&mut source, SEC, &control, |_| Ok(())).unwrap_err();
        assert_eq!(error, "Microphone input failed (-899)");
        assert_eq!(source.backend.open_attempts, 6);
    }

    #[test]
    fn a_stalled_route_reopens_but_a_quiet_microphone_stays_open() {
        let sample = |value| Step::Samples {
            count: 240,
            value,
            advance_ns: 5 * MS,
            xrun_delta_before: 0,
            xrun_delta_during: 0,
            hw_jump_frames: 0,
            stop_at_after: None,
        };
        let empty = |advance_ns| Step::Empty { advance_ns, stop_at_after: None };
        let (mut source, _, _, _) = setup(
            vec![sample(12), empty(4 * SEC), sample(0), empty(4 * SEC), empty(SEC)],
            vec![OpenPlan::Ok(vec![sample(21)])],
            Policy::default(),
        );
        let mut buf = [0; 240];
        for count in [240, 0, 240, 0] {
            assert_eq!(source.read(&mut buf).unwrap(), count);
            assert_eq!(source.backend.open_attempts, 0);
        }
        assert_eq!(source.read(&mut buf).unwrap(), 0);
        assert_eq!(source.backend.open_attempts, 1);
        assert_eq!(source.read(&mut buf).unwrap(), 240);
        assert_eq!(buf, [21; 240]);
    }

    #[test]
    fn release_during_route_backoff_keeps_the_last_partial_audio_frame() {
        let (mut source, control, _, _) = setup(
            vec![
                Step::Samples {
                    count: 240,
                    value: 15,
                    advance_ns: 5 * MS,
                    xrun_delta_before: 0,
                    xrun_delta_during: 0,
                    hw_jump_frames: 0,
                    stop_at_after: None,
                },
                Step::Error {
                    code: AAUDIO_ERROR_DISCONNECTED,
                    state: Some(AAUDIO_STREAM_STATE_DISCONNECTED),
                },
            ],
            vec![OpenPlan::Err(OpenError {
                code: Some(AAUDIO_ERROR_UNAVAILABLE),
                message: "busy".into(),
            })],
            Policy::default(),
        );
        source.backend.on_sleep = Some(Box::new(|elapsed, ctrl| {
            ctrl.stop(SEC + 5 * MS + elapsed);
        }));
        let mut pcm = Vec::new();
        let drain = capture::run(&mut source, SEC, &control, |data| {
            pcm.extend_from_slice(data);
            Ok(())
        }).unwrap().unwrap();
        assert_eq!(pcm, vec![15; 240]);
        assert_eq!((drain.delivered, drain.target), (240, 240));
        assert_eq!(source.backend.open_attempts, 1);
        assert_eq!(source.backend.slept_ns, 5 * MS);
    }

    #[test]
    fn release_or_cancel_inside_reopen_closes_the_new_stream_without_reading_it() {
        for cancel in [false, true] {
            let (mut source, control, _, events) = setup(
                vec![
                    Step::Samples {
                        count: 240,
                        value: 42,
                        advance_ns: 5 * MS,
                        xrun_delta_before: 0,
                        xrun_delta_during: 0,
                        hw_jump_frames: 0,
                        stop_at_after: None,
                    },
                    Step::Error {
                        code: AAUDIO_ERROR_DISCONNECTED,
                        state: Some(AAUDIO_STREAM_STATE_DISCONNECTED),
                    },
                ],
                vec![OpenPlan::Ok(vec![])],
                Policy::default(),
            );
            source.backend.on_open = Some(if cancel {
                Control::cancel
            } else {
                |ctrl| ctrl.stop(SEC + 5 * MS)
            });
            let mut pcm = Vec::new();
            let drain = capture::run(&mut source, SEC, &control, |data| {
                pcm.extend_from_slice(data);
                Ok(())
            })
            .unwrap();
            assert_eq!(drain.is_none(), cancel);
            assert_eq!(pcm, vec![42; if cancel { 0 } else { 240 }]);
            assert_eq!(source.backend.slept_ns, 0);
            assert_eq!(events.lock().unwrap().last(), Some(&Event::Closed(1)));
        }
    }

    #[test]
    fn stop_or_cancel_aborts_disconnect_recovery_and_backoff_promptly() {
        // Stop already set when disconnect occurs -> no reopen, no sleep.
        let (mut source, control, _, _) = setup(
            vec![Step::Error {
                code: AAUDIO_ERROR_DISCONNECTED,
                state: Some(AAUDIO_STREAM_STATE_DISCONNECTED),
            }],
            vec![OpenPlan::Ok(vec![])],
            Policy::default(),
        );
        control.stop(SEC + 50 * MS);
        let error = capture::run(&mut source, SEC, &control, |_| Ok(())).unwrap_err();
        assert_eq!(error, "Microphone input failed (-899)");
        assert_eq!(source.backend.open_attempts, 0);
        assert_eq!(source.backend.slept_ns, 0);

        // Stop triggered mid-backoff wakes on the next 5 ms poll step.
        let (mut source, control, _, _) = setup(
            vec![Step::Error {
                code: AAUDIO_ERROR_DISCONNECTED,
                state: Some(AAUDIO_STREAM_STATE_DISCONNECTED),
            }],
            vec![
                OpenPlan::Err(OpenError {
                    code: Some(AAUDIO_ERROR_UNAVAILABLE),
                    message: "busy".into(),
                }),
                OpenPlan::Ok(vec![]),
            ],
            Policy::default(),
        );
        source.backend.on_sleep = Some(Box::new(|slept_ns, ctrl| {
            if slept_ns >= 10 * MS {
                ctrl.stop(SEC + slept_ns);
            }
        }));
        let error = capture::run(&mut source, SEC, &control, |_| Ok(())).unwrap_err();
        assert_eq!(error, "Microphone input failed (-899)");
        assert_eq!(source.backend.open_attempts, 1);
        assert_eq!(source.backend.slept_ns, 10 * MS);

        // Cancel triggered mid-backoff wakes on the next 5 ms poll step and returns Ok(None).
        let (mut source, control, _, _) = setup(
            vec![Step::Error {
                code: AAUDIO_ERROR_DISCONNECTED,
                state: Some(AAUDIO_STREAM_STATE_DISCONNECTED),
            }],
            vec![
                OpenPlan::Err(OpenError {
                    code: Some(AAUDIO_ERROR_UNAVAILABLE),
                    message: "busy".into(),
                }),
                OpenPlan::Ok(vec![]),
            ],
            Policy::default(),
        );
        source.backend.on_sleep = Some(Box::new(|slept_ns, ctrl| {
            if slept_ns >= 10 * MS {
                ctrl.cancel();
            }
        }));
        let result = capture::run(&mut source, SEC, &control, |_| Ok(())).unwrap();
        assert!(result.is_none());
        assert_eq!(source.backend.open_attempts, 1);
        assert_eq!(source.backend.slept_ns, 10 * MS);
    }

    #[test]
    fn stop_right_after_overrun_waits_for_backlog_drain_before_locking_timestamp() {
        let (mut source, control, _, _) = setup(
            vec![
                Step::Samples {
                    count: 960,
                    value: 1,
                    advance_ns: 20 * MS,
                    xrun_delta_before: 0,
                    xrun_delta_during: 0,
                    hw_jump_frames: 0,
                    stop_at_after: None,
                },
                Step::Empty {
                    advance_ns: 0,
                    stop_at_after: None,
                },
                // Overrun leaves 1920 backlog frames in the stream; stop fires before backlog drains.
                Step::Samples {
                    count: 1920,
                    value: 2,
                    advance_ns: 300 * MS,
                    xrun_delta_before: 0,
                    xrun_delta_during: 1,
                    hw_jump_frames: 10_000,
                    stop_at_after: Some(SEC + 330 * MS),
                },
                // Once backlog empties, rebase clears the 10,000-frame jump.
                Step::Empty {
                    advance_ns: 0,
                    stop_at_after: None,
                },
                Step::Samples {
                    count: 480,
                    value: 3,
                    advance_ns: 10 * MS,
                    xrun_delta_before: 0,
                    xrun_delta_during: 0,
                    hw_jump_frames: 0,
                    stop_at_after: None,
                },
            ],
            vec![],
            Policy::default(),
        );
        let drain = capture::run(&mut source, SEC, &control, |_| Ok(()))
            .unwrap()
            .unwrap();
        assert!(drain.timestamped);
        assert_eq!(drain.delivered, drain.target);
        assert_eq!(drain.delivered, 960 + 1920 + 480);
    }
}
