//! Pane ownership, ordered Opus transport and server-side credential lookup.
use super::*;
use graffitty_dictation_audio::realtime::{self, Input, MAX_QUEUE, Transcript};
use std::sync::Mutex;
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
    /// Finish waits here while the worker's queue is full, such as during a
    /// slow provider setup. Every queued batch is already accepted.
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
        self.touched.elapsed() > Duration::from_secs(30)
            || self.started.elapsed() > Duration::from_secs(630)
    }
    /// Hand a waiting Finish to the worker once it has room.
    pub fn deliver_finish(&mut self) {
        if self.finish_pending
            && !matches!(
                self.tx.try_send(Input::Finish),
                Err(mpsc::TrySendError::Full(_))
            )
        {
            self.finish_pending = false;
        }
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
            if self.workers.len() >= MAX_WORKERS || self.live.len() >= MAX_SESSIONS {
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
                match session.tx.try_send(Input::Audio(pcm)) {
                    Ok(()) => (),
                    // The worker may still be publishing its setup error after
                    // dropping the receiver. Let polling deliver that error.
                    Err(mpsc::TrySendError::Disconnected(_)) => return ready(session.snapshot()),
                    Err(mpsc::TrySendError::Full(_)) => {
                        // Decoder state has advanced; this stream cannot be retried.
                        session.finishing = true;
                        session.canceled.store(true, Ordering::Release);
                        return Err(api::error(
                            "dictation_upload",
                            "Live audio upload could not keep up",
                        ));
                    }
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
                    match session.tx.try_send(Input::Finish) {
                        Ok(()) => (),
                        Err(mpsc::TrySendError::Disconnected(_)) => {
                            return ready(session.snapshot());
                        }
                        // All audio is queued; releasing the microphone must not
                        // discard it. The server tick delivers Finish later.
                        Err(mpsc::TrySendError::Full(_)) => session.finish_pending = true,
                    }
                    session.finishing = true;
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
                .request(&config, 7, "dictation.live.append", &params, Some(&[0, 0]))
                .is_err()
        );
        assert!(
            service
                .request(&config, 7, "dictation.live.finish", &params, None)
                .is_err()
        );
        service
            .request(&config, 8, "dictation.cancel", &params, None)
            .unwrap();
        assert!(!canceled.load(Ordering::Acquire));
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
            "Queue overflow terminates the codec stream"
        );
        service
            .request(&config, 7, "dictation.cancel", &params, None)
            .unwrap();
        assert!(canceled.load(Ordering::Acquire));
        assert!(service.live.is_empty());
    }
}
