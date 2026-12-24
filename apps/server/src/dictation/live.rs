//! Pane ownership, ordered Opus transport and server-side credential lookup.
use super::*;
use graffitty_dictation_audio::realtime::{self, Input, MAX_QUEUE, Transcript};
use std::{collections::VecDeque, sync::Mutex};
/// Decoded audio kept past the worker's queue: 90 s of 100 ms batches, more
/// than a client resends at once after a lost connection.
const MAX_WAITING: usize = 900;
/// Longer than a client waits for a reply, so a reconnect finds its job.
const KEEP: Duration = Duration::from_secs(90);
/// A connected client polls ten times a second. After this long without a
/// request, a job gives way to a new recording when the server is full.
const SILENT: Duration = Duration::from_secs(15);
pub(super) struct Session {
    pub owner: u64,
    tx: mpsc::SyncSender<Input>,
    state: Arc<Mutex<Transcript>>,
    canceled: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
    offset: usize,
    decoder: graffitty_dictation_audio::live::LiveDecoder,
    samples: usize,
    finishing: bool,
    /// Accepted audio waits here while the worker's queue is full, such as
    /// after a reconnect sends a backlog at once.
    waiting: VecDeque<Vec<u8>>,
    /// Finish waits for that audio and for room in the queue.
    finish_pending: bool,
    touched: Instant,
    started: Instant,
}
impl Drop for Session {
    fn drop(&mut self) {
        self.canceled.store(true, Ordering::Release);
    }
}
impl Session {
    pub fn expired(&self) -> bool {
        self.touched.elapsed() > KEEP
            || self.started.elapsed() > Duration::from_secs(630)
    }
    /// Hand waiting audio, then a waiting Finish, to the worker as it has
    /// room. False once the worker is gone.
    pub fn deliver(&mut self) -> bool {
        while let Some(pcm) = self.waiting.pop_front() {
            match self.tx.try_send(Input::Audio(pcm)) {
                Ok(()) => (),
                Err(mpsc::TrySendError::Full(Input::Audio(pcm))) => {
                    self.waiting.push_front(pcm);
                    return true;
                }
                Err(_) => return false,
            }
        }
        if self.finish_pending {
            match self.tx.try_send(Input::Finish) {
                Ok(()) => self.finish_pending = false,
                Err(mpsc::TrySendError::Full(_)) => (),
                Err(mpsc::TrySendError::Disconnected(_)) => return false,
            }
        }
        true
    }
    fn snapshot(&self) -> Value {
        let state = self.state.lock().unwrap();
        json!({"text":state.text(), "done":state.done, "error":state.error, "received":self.offset,
            "needs_key":state.error.as_deref().is_some_and(|error| error.starts_with(provider::NO_KEY))})
    }
}
impl Service {
    pub(super) fn live_request(
        &mut self,
        config: &Config,
        owner: u64,
        method: &str,
        params: &Value,
        bytes: Option<&[u8]>,
    ) -> Result<api::Reply, Error> {
        let ready = |value| Ok(api::Reply::Ready(json!({"result":value})));
        if !config.enabled {
            return Err(api::error("dictation_disabled", DISABLED_MESSAGE));
        }
        if method == "dictation.live.begin" {
            // Jobs kept for a reconnect must not block a new recording.
            let full = |s: &Self| s.workers.len() >= MAX_WORKERS || s.live.len() >= MAX_SESSIONS;
            if full(self)
                && let Some(silent) = self
                    .live
                    .iter()
                    .filter(|(_, s)| s.touched.elapsed() > SILENT)
                    .max_by_key(|(_, s)| s.touched.elapsed())
                    .map(|(job, _)| job.clone())
            {
                self.live.remove(&silent);
                self.workers.remove(&silent);
            }
            if full(self) {
                return Err(api::error("busy", "Dictation is busy; retry shortly"));
            }
            let rate = graffitty_dictation_audio::RATE;
            if params["format"] != "opus" || params["sample_rate"].as_u64() != Some(rate as u64) {
                return Err(api::error(
                    "dictation_format",
                    "Expected mono Opus at 48 kHz",
                ));
            }
            let decoder = graffitty_dictation_audio::live::LiveDecoder::new()
                .map_err(|e| api::error("dictation_format", &e))?;
            // All recognition choices are owned by server.toml, never the caller.
            let candidates = config.candidates("");
            let language = config.language.clone();
            let secret = self.secret;
            let (tx, rx) = mpsc::sync_channel(MAX_QUEUE);
            let state = Arc::new(Mutex::new(Transcript::default()));
            let canceled = Arc::new(AtomicBool::new(false));
            let done = Arc::new(AtomicBool::new(false));
            let session = Session {
                owner,
                tx,
                state: state.clone(),
                canceled: canceled.clone(),
                done: done.clone(),
                offset: 0,
                decoder,
                samples: 0,
                finishing: false,
                waiting: VecDeque::new(),
                finish_pending: false,
                touched: Instant::now(),
                started: Instant::now(),
            };
            std::thread::Builder::new()
                .name("dictation-live".into())
                .spawn(move || {
                    let result = (|| {
                        let (name, provider, key) = provider::select(&candidates, secret)?;
                        let config = realtime::Provider {
                            model: provider.model,
                            base_url: provider.base_url,
                        };
                        realtime::run(&name, &config, &key, &language, rx, &state, &canceled)
                    })();
                    let mut state = state.lock().unwrap();
                    if let Err(error) = result {
                        state.error = Some(error);
                    }
                    state.done = true;
                    done.store(true, Ordering::Release);
                })?;
            let job = uuid::Uuid::new_v4().to_string();
            self.workers.insert(
                job.clone(),
                Work {
                    owner,
                    canceled: session.canceled.clone(),
                    done: session.done.clone(),
                },
            );
            self.live.insert(job.clone(), session);
            return ready(json!({"job":job}));
        }
        let job = params["job"].as_str().ok_or("Expected dictation job")?;
        let session = self
            .live
            .get_mut(job)
            .filter(|s| s.owner == owner)
            .ok_or_else(|| {
                api::error(
                    "dictation_expired",
                    "Dictation expired or belongs to another pane",
                )
            })?;
        session.touched = Instant::now();
        // Setup can fail before the client's first buffered audio arrives.
        // Keep that actionable error instead of replacing it with queue failure.
        if session.state.lock().unwrap().error.is_some() {
            return ready(session.snapshot());
        }
        match method {
            "dictation.live.append" => {
                let audio = bytes.ok_or("Expected binary Opus batch")?;
                // A lost connection's append can arrive after its replacement
                // resent the same audio.
                if params["offset"].as_u64().is_some_and(|at| at.saturating_add(audio.len() as u64) <= session.offset as u64) {
                    return ready(session.snapshot());
                }
                if session.finishing
                    || params["offset"].as_u64() != Some(session.offset as u64)
                    || audio.len() > graffitty_dictation_audio::live::MAX_BATCH_BYTES
                {
                    return Err(api::error(
                        "dictation_upload",
                        "Live audio is too large, incomplete, or out of order",
                    ));
                }
                // Bounded decode (at most 140 ms); provider adapters still receive PCM.
                let pcm = session
                    .decoder
                    .decode(audio)
                    .map_err(|e| api::error("dictation_upload", &e))?;
                let samples = pcm.len() / 2;
                if session.samples + samples > graffitty_dictation_audio::MAX_RECORDING_SAMPLES {
                    session.finishing = true;
                    session.canceled.store(true, Ordering::Release);
                    return Err(api::error(
                        "dictation_upload",
                        "Live audio exceeds ten minutes",
                    ));
                }
                if session.waiting.len() >= MAX_WAITING {
                    // Decoder state has advanced; this stream cannot be retried.
                    session.finishing = true;
                    session.canceled.store(true, Ordering::Release);
                    return Err(api::error(
                        "dictation_upload",
                        "Live audio upload could not keep up",
                    ));
                }
                session.waiting.push_back(pcm);
                // The worker may still be publishing its setup error after
                // dropping the receiver. Let polling deliver that error.
                if !session.deliver() {
                    return ready(session.snapshot());
                }
                session.offset += audio.len();
                session.samples += samples;
            }
            "dictation.live.finish" => {
                if params["offset"].as_u64() != Some(session.offset as u64)
                    || !session.decoder.finished()
                {
                    return Err(api::error(
                        "dictation_upload",
                        "Live audio upload is incomplete",
                    ));
                }
                if !session.finishing {
                    // All audio is accepted; releasing the microphone must not
                    // discard it. The server tick delivers what waits.
                    session.finish_pending = true;
                    session.finishing = true;
                    session.deliver();
                }
            }
            "dictation.live.poll" => (),
            _ => {
                return Err(api::error(
                    "unknown_method",
                    "Unknown live dictation method",
                ));
            }
        }
        ready(session.snapshot())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn live_opus_rpc_requires_codec_tail_and_bounds_decoded_duration() {
        let config = Config {
            enabled: true,
            ..Config::default()
        };
        let mut service = Service::default();
        for params in [
            json!({"format":"pcm16", "sample_rate":48000}),
            json!({"format":"ogg-opus", "sample_rate":48000}),
            json!({"format":"opus", "sample_rate":16000}),
        ] {
            assert!(
                service
                    .request(&config, 7, "dictation.live.begin", &params, None)
                    .is_err()
            );
        }
        let (tx, rx) = mpsc::sync_channel(10);
        service.live.insert(
            "fixture".into(),
            Session {
                owner: 7,
                tx,
                state: Arc::new(Mutex::new(Transcript::default())),
                canceled: Arc::new(AtomicBool::new(false)),
                done: Arc::new(AtomicBool::new(false)),
                offset: 0,
                decoder: graffitty_dictation_audio::live::LiveDecoder::new().unwrap(),
                samples: 0,
                finishing: false,
                waiting: VecDeque::new(),
                finish_pending: false,
                touched: Instant::now(),
                started: Instant::now(),
            },
        );
        let mut encoder = graffitty_dictation_audio::live::LiveEncoder::new().unwrap();
        let first = encoder.encode(&[0.1; 4800], false).unwrap();
        let tail = encoder.encode(&[0.1; 17], true).unwrap();
        service
            .request(
                &config,
                7,
                "dictation.live.append",
                &json!({"job":"fixture", "offset":0}),
                Some(&first),
            )
            .unwrap();
        assert!(
            service
                .request(
                    &config,
                    7,
                    "dictation.live.finish",
                    &json!({"job":"fixture", "offset":first.len()}),
                    None
                )
                .is_err()
        );
        // The tiny compressed tail must not evade the ten-minute decoded limit.
        let actual = service.live["fixture"].samples;
        service.live.get_mut("fixture").unwrap().samples = graffitty_dictation_audio::RATE * 600;
        // The duration violation must fail closed.
        assert!(
            service
                .request(
                    &config,
                    7,
                    "dictation.live.append",
                    &json!({"job":"fixture", "offset":first.len()}),
                    Some(&tail)
                )
                .is_err()
        );
        assert!(service.live["fixture"].canceled.load(Ordering::Acquire));
        // Reset the test fixture to check the normal final-tail path as well.
        let session = service.live.get_mut("fixture").unwrap();
        session.decoder = graffitty_dictation_audio::live::LiveDecoder::new().unwrap();
        session.decoder.decode(&first).unwrap();
        session.samples = actual;
        session.finishing = false;
        session.canceled.store(false, Ordering::Release);
        service
            .request(
                &config,
                7,
                "dictation.live.append",
                &json!({"job":"fixture", "offset":first.len()}),
                Some(&tail),
            )
            .unwrap();
        let offset = first.len() + tail.len();
        assert_eq!(service.live["fixture"].samples, 4817);
        assert!(
            service
                .request(
                    &config,
                    7,
                    "dictation.live.append",
                    &json!({"job":"fixture", "offset":offset}),
                    Some(&tail)
                )
                .is_err()
        );
        service
            .request(
                &config,
                7,
                "dictation.live.finish",
                &json!({"job":"fixture", "offset":offset}),
                None,
            )
            .unwrap();
        let Input::Audio(first_pcm) = rx.recv().unwrap() else {
            panic!()
        };
        let Input::Audio(tail_pcm) = rx.recv().unwrap() else {
            panic!()
        };
        assert_eq!(first_pcm.len() + tail_pcm.len(), 4817 * 2);
        assert!(matches!(rx.recv().unwrap(), Input::Finish));
    }

    #[test]
    fn releasing_the_microphone_with_a_full_queue_keeps_the_recording() {
        // A slow provider setup: the worker has not drained anything yet.
        let (tx, rx) = mpsc::sync_channel(1);
        let canceled = Arc::new(AtomicBool::new(false));
        let mut service = Service::default();
        service.live.insert(
            "fixture".into(),
            Session {
                owner: 7,
                tx,
                state: Arc::new(Mutex::new(Transcript::default())),
                canceled: canceled.clone(),
                done: Arc::new(AtomicBool::new(false)),
                offset: 0,
                decoder: graffitty_dictation_audio::live::LiveDecoder::new().unwrap(),
                samples: 0,
                finishing: false,
                waiting: VecDeque::new(),
                finish_pending: false,
                touched: Instant::now(),
                started: Instant::now(),
            },
        );
        let config = Config {
            enabled: true,
            ..Config::default()
        };
        let mut encoder = graffitty_dictation_audio::live::LiveEncoder::new().unwrap();
        let last = encoder.encode(&[0.1; 4800], true).unwrap();
        service
            .request(
                &config,
                7,
                "dictation.live.append",
                &json!({"job":"fixture", "offset":0}),
                Some(&last),
            )
            .unwrap();
        // The release arrives while that last batch still fills the queue.
        let finish = json!({"job":"fixture", "offset":last.len()});
        let reply = service
            .request(&config, 7, "dictation.live.finish", &finish, None)
            .expect("a full queue must not fail the recording");
        let api::Reply::Ready(reply) = reply else {
            panic!("Expected immediate reply")
        };
        assert_eq!(reply["result"]["done"], false);
        assert_eq!(reply["result"]["error"], Value::Null);
        assert!(!canceled.load(Ordering::Acquire));
        // A repeated release neither fails nor queues a second Finish.
        service
            .request(&config, 7, "dictation.live.finish", &finish, None)
            .unwrap();
        assert!(matches!(rx.try_recv(), Ok(Input::Audio(_))));
        assert!(rx.try_recv().is_err(), "Finish waits for room");
        // The worker made room: the next server tick delivers Finish once.
        service.poll();
        assert!(matches!(rx.try_recv(), Ok(Input::Finish)));
        service.poll();
        assert!(rx.try_recv().is_err());
        assert!(!service.live["fixture"].finish_pending);
    }

    /// A reconnect sends the audio recorded meanwhile at once, faster than
    /// the provider takes it.
    #[test]
    fn a_backlog_after_a_reconnect_reaches_the_worker_in_order() {
        let (tx, rx) = mpsc::sync_channel(2);
        let mut service = Service::default();
        let old = Instant::now().checked_sub(SILENT * 2).unwrap();
        service.live.insert(
            "fixture".into(),
            Session {
                owner: 7,
                tx,
                state: Arc::new(Mutex::new(Transcript::default())),
                canceled: Arc::new(AtomicBool::new(false)),
                done: Arc::new(AtomicBool::new(false)),
                offset: 0,
                decoder: graffitty_dictation_audio::live::LiveDecoder::new().unwrap(),
                samples: 0,
                finishing: false,
                waiting: VecDeque::new(),
                finish_pending: false,
                touched: old,
                started: old,
            },
        );
        let config = Config {
            enabled: true,
            ..Config::default()
        };
        service.poll();
        assert!(service.live.contains_key("fixture"), "kept through an outage");
        let mut encoder = graffitty_dictation_audio::live::LiveEncoder::new().unwrap();
        let mut offset = 0;
        for n in 0..=400 {
            let audio = encoder.encode(&[0.1; 4800], n == 400).unwrap();
            let params = json!({"job":"fixture","offset":offset});
            service
                .request(&config, 7, "dictation.live.append", &params, Some(&audio))
                .unwrap();
            offset += audio.len();
        }
        let finish = json!({"job":"fixture","offset":offset});
        service
            .request(&config, 7, "dictation.live.finish", &finish, None)
            .unwrap();
        let mut bytes = 0;
        let mut finished = 0;
        for _ in 0..500 {
            while let Ok(input) = rx.try_recv() {
                match input {
                    Input::Audio(pcm) => {
                        assert_eq!(finished, 0, "Finish comes last");
                        bytes += pcm.len();
                    }
                    Input::Finish => finished += 1,
                }
            }
            service.poll();
        }
        assert_eq!(bytes / 2, service.live["fixture"].samples);
        assert_eq!(finished, 1);
    }

    #[test]
    fn a_silent_job_gives_way_to_a_new_recording_only_when_full() {
        let config = Config {
            enabled: true,
            ..Config::default()
        };
        let mut service = Service::default();
        let add = |service: &mut Service, job: &str, silent: Duration| {
            let (tx, _) = mpsc::sync_channel(1);
            let canceled = Arc::new(AtomicBool::new(false));
            let done = Arc::new(AtomicBool::new(false));
            service.workers.insert(job.into(), Work { owner: 7, canceled: canceled.clone(), done: done.clone() });
            service.live.insert(
                job.into(),
                Session {
                    owner: 7,
                    tx,
                    state: Arc::new(Mutex::new(Transcript::default())),
                    canceled: canceled.clone(),
                    done,
                    offset: 0,
                    decoder: graffitty_dictation_audio::live::LiveDecoder::new().unwrap(),
                    samples: 0,
                    finishing: false,
                    waiting: VecDeque::new(),
                    finish_pending: false,
                    touched: Instant::now().checked_sub(silent).unwrap(),
                    started: Instant::now(),
                },
            );
            canceled
        };
        let begin = json!({"format":"opus","sample_rate":48000});
        add(&mut service, "active", Duration::ZERO);
        let busy = add(&mut service, "busy", Duration::ZERO);
        assert!(service.request(&config, 7, "dictation.live.begin", &begin, None).is_err());
        assert!(!busy.load(Ordering::Acquire));
        service.live.remove("busy");
        service.workers.remove("busy");
        let silent = add(&mut service, "silent", SILENT * 2);
        service.request(&config, 7, "dictation.live.begin", &begin, None).unwrap();
        assert!(silent.load(Ordering::Acquire), "its provider connection closes");
        assert!(service.live.contains_key("active") && !service.live.contains_key("silent"));
    }

    #[test]
    fn live_rpc_is_owned_ordered_bounded_and_cancel_drops_worker() {
        let (tx, _rx) = mpsc::sync_channel(1);
        let canceled = Arc::new(AtomicBool::new(false));
        let mut service = Service::default();
        service.live.insert(
            "fixture".into(),
            Session {
                owner: 7,
                tx,
                state: Arc::new(Mutex::new(Transcript::default())),
                canceled: canceled.clone(),
                done: Arc::new(AtomicBool::new(false)),
                offset: 0,
                decoder: graffitty_dictation_audio::live::LiveDecoder::new().unwrap(),
                samples: 0,
                finishing: false,
                waiting: VecDeque::new(),
                finish_pending: false,
                touched: Instant::now(),
                started: Instant::now(),
            },
        );
        let config = Config {
            enabled: true,
            ..Config::default()
        };
        let params = json!({"job":"fixture","offset":0});
        let mut encoder = graffitty_dictation_audio::live::LiveEncoder::new().unwrap();
        let audio = encoder.encode(&[0.1; 4800], false).unwrap();
        assert!(
            service
                .request(&config, 8, "dictation.live.append", &params, Some(&[0, 0]))
                .is_err()
        );
        assert!(
            service
                .request(&config, 7, "dictation.live.append", &params, Some(&[0]))
                .is_err()
        );
        service
            .request(&config, 7, "dictation.live.append", &params, Some(&audio))
            .unwrap();
        assert!(
            service
                .request(&config, 7, "dictation.live.append", &params, Some(&vec![0; audio.len() + 1]))
                .is_err(),
            "audio past the received offset must start there"
        );
        // A resend of received audio changes nothing.
        let samples = service.live["fixture"].samples;
        service
            .request(&config, 7, "dictation.live.append", &params, Some(&audio))
            .unwrap();
        assert_eq!(service.live["fixture"].samples, samples);
        assert_eq!(service.live["fixture"].offset, audio.len());
        assert!(
            service
                .request(&config, 7, "dictation.live.finish", &params, None)
                .is_err()
        );
        service
            .request(&config, 8, "dictation.cancel", &params, None)
            .unwrap();
        assert!(!canceled.load(Ordering::Acquire));
        // A full worker queue keeps later audio waiting, up to its bound.
        let session = service.live.get_mut("fixture").unwrap();
        session.waiting.resize(MAX_WAITING, Vec::new());
        assert!(
            service
                .request(
                    &config,
                    7,
                    "dictation.live.append",
                    &json!({"job":"fixture","offset":audio.len()}),
                    Some(&encoder.encode(&[], true).unwrap())
                )
                .is_err()
        );
        assert!(
            canceled.load(Ordering::Acquire),
            "Overflow terminates the codec stream"
        );
        service
            .request(&config, 7, "dictation.cancel", &params, None)
            .unwrap();
        assert!(canceled.load(Ordering::Acquire));
        assert!(service.live.is_empty());
    }
}
