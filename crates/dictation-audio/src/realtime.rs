//! Streaming transcription shared by device microphones and the session server.
mod openai;
mod provider;
use crate::client_provider::{BAD_KEY, FAILED, MODEL, QUOTA};
use base64::{Engine, engine::general_purpose::STANDARD};
pub use provider::valid_url;
use serde_json::{Value, json};
use std::{
    io,
    net::{TcpStream, ToSocketAddrs},
    sync::Mutex,
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use tungstenite::{Message, client::IntoClientRequest, stream::MaybeTlsStream};

/// Audio waits here until the provider is ready: the whole connection
/// interval and then the whole setup interval at 100 ms batches, the codec
/// tail, then Finish (about 2.3 MB of PCM).
pub const MAX_QUEUE: usize =
    ((CONNECT_TIMEOUT.as_millis() + SETUP_TIMEOUT.as_millis()) / 100) as usize + 2;
const MAX_TEXT: usize = 64 * 1024;
/// TCP, TLS and WebSocket handshakes. Provider setup has its own interval after it.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(12);
const SETUP_TIMEOUT: Duration = Duration::from_secs(12);
const FINAL_TIMEOUT: Duration = Duration::from_secs(12);
/// Gemini sends input transcription apart from turn completion, in either
/// order. After completion, wait this long past the last transcription.
const LATE_GRACE: Duration = Duration::from_millis(300);
type Socket = tungstenite::WebSocket<MaybeTlsStream<TcpStream>>;

pub enum Input {
    Audio(Vec<u8>),
    Finish,
}
#[derive(Default)]
pub struct Transcript {
    committed: String,
    interim: String,
    /// The interim belongs to a segment that already ended: a turn completed
    /// mid-hold, or an empty final arrived. A later hypothesis only replaces
    /// it when it extends it.
    closed: bool,
    pub done: bool,
    pub error: Option<String>,
    pub transport_failure: Option<TransportFailure>,
}
impl Transcript {
    pub fn text(&self) -> String {
        if self.interim.is_empty() {
            self.committed.clone()
        } else if self.committed.is_empty() || self.interim.starts_with(&self.committed) {
            self.interim.clone()
        } else {
            format!("{} {}", self.committed, self.interim)
        }
    }
    fn receive(&mut self, event: &Value) -> Result<(), String> {
        if !event["error"].is_null() {
            return Err(provider::response_error(event));
        }
        // goAway only announces that the connection ends after `timeLeft`;
        // the stream keeps working until then (see `stream`).
        let content = &event["serverContent"];
        if let Some(text) = content["interimInputTranscription"]["text"].as_str() {
            let text = text.trim();
            // The next segment after a pause must not erase words heard only as interim.
            if self.closed && !text.starts_with(self.interim.as_str()) {
                self.settle();
            }
            self.interim = text.into();
        }
        if let Some(text) = content["inputTranscription"]["text"].as_str() {
            let text = text.trim();
            if text.is_empty() {
                // No final text replaced the hypothesis, so a short word is kept.
                self.close_segment();
            } else {
                if !self.committed.is_empty() {
                    self.committed.push(' ');
                }
                self.committed.push_str(text);
                self.interim.clear();
                self.closed = false;
            }
        }
        if self.committed.len() + self.interim.len() > MAX_TEXT {
            return Err("Transcript is too long.".into());
        }
        Ok(())
    }
    /// The last hypothesis is the result when no final text replaced it:
    /// a short word may only ever arrive as an interim transcription.
    fn settle(&mut self) {
        self.committed = self.text();
        self.interim.clear();
        self.closed = false;
    }
    /// Its final text may still arrive and replace the interim; otherwise the
    /// interim is kept when the next segment starts.
    fn close_segment(&mut self) {
        self.closed = !self.interim.is_empty();
    }
}

#[derive(Default)]
pub struct Provider {
    pub model: String,
    pub base_url: String,
}

/// The device uses the official URL. The server can override it in its own config.
pub fn endpoint(provider: &str) -> Option<&'static str> {
    match provider {
        "gemini" => Some("https://generativelanguage.googleapis.com/v1beta"),
        "openai" => Some("https://api.openai.com/v1"),
        _ => None,
    }
}

/// The caller owns the worker thread and the microphone queue.
pub fn run(
    name: &str,
    config: &Provider,
    key: &str,
    language: &str,
    input: mpsc::Receiver<Input>,
    state: &Mutex<Transcript>,
    canceled: &AtomicBool,
) -> Result<(), String> {
    if !crate::client_provider::models(name).contains(&config.model.as_str()) {
        return Err(provider::UNKNOWN_MODEL.into());
    }
    let recognize = match name {
        "gemini" => stream,
        "openai" => openai::stream,
        _ => return Err(provider::UNKNOWN_MODEL.into()),
    };
    recognize(config, key, language, crate::RATE, input, state, canceled)
}

const SEND_FAILED: &str = "Live audio connection failed";
const DISCONNECTED: &str = "Live transcription disconnected before completion";
const PEER_CLOSED: &str = "Live transcription disconnected before completion. Check the server's provider model, API key and quota, then retry. The preview is preserved.";
const EXPIRED: &str = "Live transcription session expired. The preview is preserved.";
const CONNECT_TIMEOUT_MESSAGE: &str = "Live transcription connection timed out";
const SETUP_TIMEOUT_MESSAGE: &str = "Live transcription setup timed out";
const FINAL_TIMEOUT_MESSAGE: &str = "Final transcription timed out. The preview is preserved.";

/// Transport outcomes for diagnostics. Never expose provider messages or keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransportFailure {
    Disconnected,
    Expired,
    Timeout,
}

fn transport_failure(error: &str) -> Option<TransportFailure> {
    match error {
        DISCONNECTED | PEER_CLOSED | SEND_FAILED => Some(TransportFailure::Disconnected),
        EXPIRED => Some(TransportFailure::Expired),
        CONNECT_TIMEOUT_MESSAGE | SETUP_TIMEOUT_MESSAGE | FINAL_TIMEOUT_MESSAGE => Some(TransportFailure::Timeout),
        _ => None,
    }
}

pub struct Snapshot {
    pub text: String,
    pub done: bool,
    pub error: Option<String>,
    pub transport_failure: Option<TransportFailure>,
}

/// Dropping a session cancels its connection. No network operation runs on the caller.
pub struct Session {
    tx: mpsc::SyncSender<Input>,
    state: Arc<Mutex<Transcript>>,
    canceled: Arc<AtomicBool>,
    samples: usize,
    finishing: bool,
    /// Stop arrived while the queue was full. Every batch was accepted, so the
    /// next snapshot with room hands Finish to the worker instead.
    finish_pending: AtomicBool,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.canceled.store(true, Ordering::Release);
    }
}

impl Session {
    pub fn new(provider: &str, model: &str, key: &str, language: &str) -> Result<Self, String> {
        let base_url = endpoint(provider).ok_or(MODEL)?;
        if !crate::client_provider::models(provider).contains(&model) {
            return Err(MODEL.into());
        }
        if key.trim().is_empty() || key.len() > 8192 || key.chars().any(char::is_control) {
            return Err(BAD_KEY.into());
        }
        Self::start(
            provider.into(),
            Provider {
                model: model.into(),
                base_url: base_url.into(),
            },
            key.into(),
            language.into(),
        )
    }

    fn start(
        provider: String,
        config: Provider,
        key: String,
        language: String,
    ) -> Result<Self, String> {
        let (tx, rx) = mpsc::sync_channel(MAX_QUEUE);
        let state = Arc::new(Mutex::new(Transcript::default()));
        let canceled = Arc::new(AtomicBool::new(false));
        let session = Self {
            tx,
            state: state.clone(),
            canceled: canceled.clone(),
            samples: 0,
            finishing: false,
            finish_pending: AtomicBool::new(false),
        };
        std::thread::Builder::new()
            .name("device-dictation".into())
            .spawn(move || {
                let result = run(&provider, &config, &key, &language, rx, &state, &canceled);
                let mut state = state.lock().unwrap();
                state.transport_failure = result.as_ref().err().and_then(|e| transport_failure(e));
                state.error = result.err().map(|error| {
                    match error.as_str() {
                        provider::KEY_REJECTED => BAD_KEY,
                        provider::UNKNOWN_MODEL => MODEL,
                        provider::RATE_LIMITED => QUOTA,
                        _ => FAILED,
                    }
                    .into()
                });
                state.done = true;
            })
            .map_err(|_| FAILED.to_owned())?;
        Ok(session)
    }

    /// Send up to 100 ms of mono 48 kHz audio, without waiting for a response.
    pub fn append(&mut self, pcm: &[f32]) -> Result<(), String> {
        if pcm.len() > crate::live::MAX_INPUT_SAMPLES || pcm.iter().any(|s| !s.is_finite()) {
            return Err(FAILED.into());
        }
        let bytes = pcm
            .iter()
            .flat_map(|s| ((s.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes())
            .collect();
        self.append_bytes(bytes)
    }

    /// Godot already produces mono 48 kHz signed PCM16 in little-endian order.
    pub fn append_pcm16(&mut self, pcm: &[u8]) -> Result<(), String> {
        if pcm.len() > crate::live::MAX_INPUT_SAMPLES * 2 || !pcm.len().is_multiple_of(2) {
            return Err(FAILED.into());
        }
        self.append_bytes(pcm.to_vec())
    }

    fn append_bytes(&mut self, bytes: Vec<u8>) -> Result<(), String> {
        let samples = bytes.len() / 2;
        if self.finishing || self.samples + samples > crate::MAX_RECORDING_SAMPLES {
            return Err(FAILED.into());
        }
        if samples > 0 {
            self.enqueue(Input::Audio(bytes))?;
            self.samples += samples;
        }
        Ok(())
    }

    fn enqueue(&self, value: Input) -> Result<(), String> {
        match self.tx.try_send(value) {
            Ok(()) => Ok(()),
            // The worker publishes its final error just after dropping the receiver.
            Err(mpsc::TrySendError::Disconnected(_)) => Ok(()),
            Err(mpsc::TrySendError::Full(_)) => {
                self.canceled.store(true, Ordering::Release);
                Err(FAILED.into())
            }
        }
    }

    /// Never fails an accepted recording: a full queue (a slow connection or
    /// provider setup) delays Finish until a snapshot finds room.
    pub fn finish(&mut self) -> Result<(), String> {
        if !self.finishing {
            match self.tx.try_send(Input::Finish) {
                // A gone worker publishes its own result.
                Ok(()) | Err(mpsc::TrySendError::Disconnected(_)) => (),
                Err(mpsc::TrySendError::Full(_)) => {
                    self.finish_pending.store(true, Ordering::Release);
                }
            }
            self.finishing = true;
        }
        Ok(())
    }

    /// Never waits for the worker: a pending Finish is only offered.
    fn deliver_finish(&self) {
        // Taking the flag keeps concurrent snapshots from sending Finish twice.
        if self.finish_pending.swap(false, Ordering::AcqRel)
            && let Err(mpsc::TrySendError::Full(_)) = self.tx.try_send(Input::Finish)
        {
            self.finish_pending.store(true, Ordering::Release);
        }
    }

    pub fn snapshot(&self) -> Snapshot {
        self.deliver_finish();
        let state = self.state.lock().unwrap();
        Snapshot {
            text: state.text(),
            done: state.done,
            error: state.error.clone(),
            transport_failure: state.transport_failure,
        }
    }
}

fn socket(config: &Provider, key: &str, openai: bool) -> Result<Socket, String> {
    provider::valid_url(&config.base_url)?;
    let base = url::Url::parse(&config.base_url).map_err(|_| "Invalid live provider URL")?;
    let mut endpoint = base.clone();
    endpoint
        .set_scheme(if base.scheme() == "https" {
            "wss"
        } else {
            "ws"
        })
        .map_err(|_| "Invalid live provider URL")?;
    if openai {
        endpoint.set_path(&format!("{}/realtime", base.path().trim_end_matches('/')));
        endpoint.set_query(Some("intent=transcription"));
    } else {
        endpoint.set_path(&format!(
            "/ws/google.ai.generativelanguage.{}.GenerativeService.BidiGenerateContent",
            base.path().trim_matches('/')
        ));
    }
    let mut request = endpoint
        .as_str()
        .into_client_request()
        .map_err(|_| "Invalid live provider URL")?;
    let (header, value) = if openai {
        ("Authorization", format!("Bearer {key}"))
    } else {
        ("x-goog-api-key", key.to_owned())
    };
    request
        .headers_mut()
        .insert(header, value.parse().map_err(|_| "Invalid provider key")?);
    let addresses = (
        base.host_str().ok_or("Invalid live provider host")?,
        base.port_or_known_default()
            .ok_or("Invalid provider port")?,
    )
        .to_socket_addrs()
        .map_err(|_| "Live transcription connection failed")?;
    let deadline = Instant::now() + CONNECT_TIMEOUT;
    for address in addresses {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        let Ok(tcp) = TcpStream::connect_timeout(&address, remaining) else {
            continue;
        };
        tcp.set_read_timeout(Some(remaining))
            .map_err(|_| "Live socket timeout failed")?;
        tcp.set_write_timeout(Some(remaining))
            .map_err(|_| "Live socket timeout failed")?;
        let (mut socket, _) = tungstenite::client_tls_with_config(
            request,
            tcp,
            Some(
                tungstenite::protocol::WebSocketConfig::default()
                    .max_message_size(Some(1024 * 1024)),
            ),
            None,
        )
        .map_err(|error| match error {
            tungstenite::HandshakeError::Failure(tungstenite::Error::Http(response)) => {
                let detail = response.body().as_deref()
                    .and_then(|body| serde_json::from_slice::<Value>(body).ok())
                    .map(|value| provider::response_error(&value));
                if detail.as_deref() == Some(provider::KEY_REJECTED) {
                    provider::KEY_REJECTED.into()
                } else {
                    provider::http_error(response.status().as_u16())
                }
            },
            _ => "Live transcription connection failed. Check the server's network connection, provider URL and model in server.toml, then retry.".into(),
        })?;
        let tcp = match socket.get_mut() {
            MaybeTlsStream::Plain(tcp) => tcp,
            #[cfg(not(target_os = "android"))]
            MaybeTlsStream::NativeTls(tls) => tls.get_mut(),
            #[cfg(target_os = "android")]
            MaybeTlsStream::Rustls(tls) => &mut tls.sock,
            _ => return Err("Unsupported live TLS transport".into()),
        };
        tcp.set_read_timeout(Some(Duration::from_millis(20)))
            .map_err(|_| "Live socket timeout failed")?;
        tcp.set_write_timeout(Some(Duration::from_secs(3)))
            .map_err(|_| "Live socket timeout failed")?;
        return Ok(socket);
    }
    Err(CONNECT_TIMEOUT_MESSAGE.into())
}
fn send(socket: &mut Socket, value: Value) -> Result<(), String> {
    socket
        .send(Message::Text(value.to_string().into()))
        .map_err(|_| SEND_FAILED.into())
}
fn receive(socket: &mut Socket) -> Result<Option<Value>, String> {
    let message = match socket.read() {
        Ok(message) => message,
        Err(tungstenite::Error::Io(error))
            if matches!(
                error.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
            ) =>
        {
            return Ok(None);
        }
        Err(_) => return Err(DISCONNECTED.into()),
    };
    match message {
        Message::Text(text) => serde_json::from_str(&text)
            .map(Some)
            .map_err(|_| "Invalid live transcription response".into()),
        Message::Binary(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| "Invalid live transcription response".into()),
        Message::Close(_) => Err(PEER_CLOSED.into()),
        _ => Ok(None),
    }
}
fn stream(
    config: &Provider,
    key: &str,
    language: &str,
    rate: usize,
    input: mpsc::Receiver<Input>,
    state: &Mutex<Transcript>,
    canceled: &AtomicBool,
) -> Result<(), String> {
    if canceled.load(Ordering::Acquire) {
        return Ok(());
    }
    let mut socket = socket(config, key, false)?;
    send(
        &mut socket,
        json!({"setup":{
            "model":format!("models/{}", config.model.trim_start_matches("models/")),
            "generationConfig":{"responseModalities":["TEXT"]},
            "inputAudioTranscription":{"mode":"VERBATIM", "languageCodes":if language.is_empty() || language == "auto" { vec![] } else { vec![provider::language_code(language)] }},
            "realtimeInputConfig":{"automaticActivityDetection":{"disabled":true}}
        }}),
    )?;
    let started = Instant::now();
    let mut ready = false;
    let mut sent = false;
    let mut ending: Option<Instant> = None;
    // After activityEnd: when the turn completed or transcription last arrived.
    let mut settled: Option<Instant> = None;
    let mut resampler = Resampler::new(rate);
    // Gemini announces the end of a connection's lifetime with goAway and its
    // `timeLeft`. Recording and finalization continue until it closes.
    let mut going_away = false;
    loop {
        if canceled.load(Ordering::Acquire) {
            return Ok(());
        }
        if !ready && started.elapsed() >= SETUP_TIMEOUT {
            return Err(SETUP_TIMEOUT_MESSAGE.into());
        }
        if settled.is_some_and(|at| at.elapsed() >= LATE_GRACE)
            || (settled.is_some() && ending.is_some_and(|at| at.elapsed() >= FINAL_TIMEOUT))
        {
            state.lock().unwrap().settle();
            return Ok(());
        }
        if ending.is_some_and(|at| at.elapsed() >= FINAL_TIMEOUT) {
            return Err(FINAL_TIMEOUT_MESSAGE.into());
        }
        if started.elapsed() >= Duration::from_secs(615) {
            return Err("Live transcription reached its time limit".into());
        }
        if ready && ending.is_none() {
            // Bounded bursts leave room for receiving interim hypotheses during upload.
            for _ in 0..8 {
                match input.try_recv() {
                    Ok(Input::Audio(raw)) => {
                        if !sent {
                            send(&mut socket, json!({"realtimeInput":{"activityStart":{}}}))?;
                            sent = true;
                        }
                        let pcm = resampler.convert(&raw);
                        if !pcm.is_empty() {
                            send(
                                &mut socket,
                                json!({"realtimeInput":{"audio":{"data":STANDARD.encode(pcm),"mimeType":"audio/pcm;rate=16000"}}}),
                            )?;
                        }
                    }
                    Ok(Input::Finish) => {
                        if !sent {
                            return Ok(());
                        }
                        // Even a partial, very short word is committed. No minimum duration,
                        // local silence gate, or artificial tail on the transcription stream.
                        send(&mut socket, json!({"realtimeInput":{"activityEnd":{}}}))?;
                        ending = Some(Instant::now());
                        break;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => return Ok(()),
                }
            }
        }
        let event = match receive(&mut socket) {
            Ok(event) => event,
            // The turn already completed: a provider closing during the grace keeps the text.
            Err(_) if settled.is_some() => {
                state.lock().unwrap().settle();
                return Ok(());
            }
            Err(_) if going_away => {
                return Err(EXPIRED.into());
            }
            Err(error) => return Err(error),
        };
        if let Some(event) = event {
            going_away |= !event["goAway"].is_null();
            let mut transcript = state.lock().unwrap();
            transcript.receive(&event)?;
            if !event["setupComplete"].is_null() {
                ready = true;
            }
            // Input transcription and turn completion are independent and
            // unordered. Keep the interim text, and let late transcription in.
            let content = &event["serverContent"];
            let completed =
                content["generationComplete"] == true || content["turnComplete"] == true;
            if ending.is_some() {
                let heard = content.get("inputTranscription").is_some()
                    || content.get("interimInputTranscription").is_some();
                if completed || (heard && settled.is_some()) {
                    settled = Some(Instant::now());
                }
            } else if completed {
                // A pause can complete a turn while the microphone is still held.
                // Recording continues; only activityEnd starts finalization.
                transcript.close_segment();
            }
        }
    }
}

/// Polyglot's causal 63-tap low-pass decimator, with a rational phase for
/// desktop 44.1 kHz capture as well as Android's native 48 kHz. State survives
/// packet boundaries, including the partial final microphone frame.
struct Resampler {
    history: [f64; 63],
    weights: [f64; 63],
    index: usize,
    phase: usize,
    rate: usize,
    target: usize,
    previous: f64,
}
impl Resampler {
    fn new(rate: usize) -> Self {
        Self::to_rate(rate, 16000)
    }
    fn to_rate(rate: usize, target: usize) -> Self {
        let cutoff = 0.45 * target.min(rate) as f64 / rate as f64;
        let mut weights = std::array::from_fn(|i| {
            let x = i as f64 - 31.0;
            (if i == 31 {
                2.0 * cutoff
            } else {
                (2.0 * std::f64::consts::PI * cutoff * x).sin() / (std::f64::consts::PI * x)
            }) * (0.54 - 0.46 * (2.0 * std::f64::consts::PI * i as f64 / 62.0).cos())
        });
        let sum: f64 = weights.iter().sum();
        for weight in &mut weights {
            *weight /= sum;
        }
        Self {
            history: [0.0; 63],
            weights,
            index: 0,
            phase: if target > rate { 0 } else { rate - 1 },
            rate,
            target,
            previous: 0.0,
        }
    }
    fn convert(&mut self, pcm: &[u8]) -> Vec<u8> {
        if self.rate == self.target {
            return pcm.to_vec();
        }
        let mut output = Vec::new();
        for &sample in pcm.as_chunks::<2>().0 {
            let sample = i16::from_le_bytes(sample) as f64;
            if self.target > self.rate {
                // Polyglot's causal linear upsampler for 16 kHz capture.
                while self.phase < self.target {
                    let fraction = self.phase as f64 / self.target as f64;
                    let value = self.previous + (sample - self.previous) * fraction;
                    output.extend_from_slice(&(value as i16).to_le_bytes());
                    self.phase += self.rate;
                }
                self.phase -= self.target;
                self.previous = sample;
                continue;
            }
            self.history[self.index] = sample;
            self.phase += self.target;
            if self.phase >= self.rate {
                self.phase -= self.rate;
                let value: f64 = self
                    .weights
                    .iter()
                    .enumerate()
                    .map(|(tap, weight)| weight * self.history[(self.index + 63 - tap) % 63])
                    .sum();
                output.extend_from_slice(
                    &(value.round().clamp(-32768.0, 32767.0) as i16).to_le_bytes(),
                );
            }
            self.index = (self.index + 1) % 63;
        }
        output
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn hypotheses_replace_instead_of_repeating_and_errors_are_not_text() {
        let mut state = Transcript::default();
        for text in ["hel", "hello", "hello world"] {
            state
                .receive(&json!({"serverContent":{"interimInputTranscription":{"text":text}}}))
                .unwrap();
            assert_eq!(state.text(), text);
        }
        state
            .receive(&json!({"serverContent":{"inputTranscription":{"text":"Hello world."}}}))
            .unwrap();
        state
            .receive(&json!({"serverContent":{"interimInputTranscription":{"text":"Next"}}}))
            .unwrap();
        assert_eq!(state.text(), "Hello world. Next");
        state.receive(&json!({"serverContent":{"interimInputTranscription":{"text":"Hello world. Next word"}}})).unwrap();
        assert_eq!(state.text(), "Hello world. Next word");
        assert!(
            state
                .receive(&json!({"error":{"message":"secret"}}))
                .is_err()
        );
        assert!(!state.text().contains("secret"));
    }

    /// A pause ends a segment whose short word may only have arrived as interim.
    #[test]
    fn transport_diagnostics_distinguish_closed_expired_and_timed_out() {
        for reason in [DISCONNECTED, SEND_FAILED, PEER_CLOSED] {
            assert_eq!(transport_failure(reason), Some(TransportFailure::Disconnected));
        }
        for reason in [SETUP_TIMEOUT_MESSAGE, CONNECT_TIMEOUT_MESSAGE, FINAL_TIMEOUT_MESSAGE] {
            assert_eq!(transport_failure(reason), Some(TransportFailure::Timeout));
        }
        assert_eq!(transport_failure(provider::KEY_REJECTED), None);
        assert_eq!(transport_failure(provider::RATE_LIMITED), None);
    }

    #[test]
    fn a_closed_segment_keeps_its_interim_and_yields_to_its_late_final() {
        let event = |content: Value| json!({ "serverContent": content });
        let interim = |text: &str| event(json!({"interimInputTranscription":{"text":text}}));
        let fin = |text: &str| event(json!({"inputTranscription":{"text":text}}));

        let mut state = Transcript::default();
        state.receive(&interim("네")).unwrap();
        state.close_segment();
        state.receive(&interim("네요")).unwrap();
        assert_eq!(
            state.text(),
            "네요",
            "a revision of the same words replaces"
        );
        state.receive(&interim("다음")).unwrap();
        assert_eq!(
            state.text(),
            "네요 다음",
            "the next segment cannot erase it"
        );
        state.receive(&interim("다음 말")).unwrap();
        assert_eq!(state.text(), "네요 다음 말");

        // Final text after the completion replaces the interim instead of repeating it.
        let mut state = Transcript::default();
        state.receive(&interim("hel")).unwrap();
        state.close_segment();
        state.receive(&fin("Hello.")).unwrap();
        state.receive(&interim("next")).unwrap();
        assert_eq!(state.text(), "Hello. next");

        // An empty final replaces nothing and also ends the segment.
        let mut state = Transcript::default();
        state.receive(&interim("네")).unwrap();
        state.receive(&fin("")).unwrap();
        assert_eq!(state.text(), "네");
        state.receive(&interim("다음")).unwrap();
        assert_eq!(state.text(), "네 다음");
        state.settle();
        assert_eq!(state.text(), "네 다음");

        // Closing with no hypothesis leaves the next interim as it is.
        let mut state = Transcript::default();
        state.close_segment();
        state.receive(&interim("hi")).unwrap();
        assert_eq!(state.text(), "hi");
    }

    /// Server dictation shows these as they are, so each names where the
    /// server is configured.
    #[test]
    fn provider_errors_name_the_server_configuration() {
        let unknown = provider::response_error(&json!({"error":{"code":"model_not_found"}}));
        assert_eq!(unknown, provider::UNKNOWN_MODEL);
        for error in [
            unknown,
            provider::response_error(&json!({"error":{"code":"invalid_api_key"}})),
            provider::response_error(&json!({"error":{"code":"server_error"}})),
            provider::http_error(500),
        ] {
            assert!(error.contains("server.toml"), "{error}");
        }
        assert!(provider::UNKNOWN_MODEL.contains("model"));
    }

    #[test]
    fn resampling_is_independent_of_packet_boundaries_and_keeps_short_tail() {
        for rate in [16000, 24000, 44100, 48000] {
            let input: Vec<u8> = (0..4817i16).flat_map(i16::to_le_bytes).collect();
            let expected = Resampler::new(rate).convert(&input);
            let mut stream = Resampler::new(rate);
            let actual: Vec<u8> = input
                .chunks(34)
                .flat_map(|chunk| stream.convert(chunk))
                .collect();
            assert_eq!(actual, expected);
            assert_eq!(actual.len(), (4817usize * 16000).div_ceil(rate) * 2);
            assert!(!Resampler::new(rate).convert(&[1, 0]).is_empty());
        }
    }

    #[test]
    fn live_stream_shows_interim_before_stop_and_waits_for_final_short_word() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (heard_tx, heard_rx) = mpsc::channel();
        let provider = std::thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            tcp.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut ws = tungstenite::accept(tcp).unwrap();
            let setup: Value = serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(setup["setup"]["model"], "models/gemini-3.5-transcribe-live");
            assert_eq!(
                setup["setup"]["inputAudioTranscription"]["languageCodes"],
                json!(["ko-KR"])
            );
            assert_eq!(
                setup["setup"]["realtimeInputConfig"]["automaticActivityDetection"]["disabled"],
                true
            );
            // Audio and Stop may already be queued before the provider is ready.
            ws.send(Message::Text(
                json!({"setupComplete":{}}).to_string().into(),
            ))
            .unwrap();
            let start: Value = serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap();
            assert!(start["realtimeInput"]["activityStart"].is_object());
            let audio: Value = serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap();
            let bytes = STANDARD
                .decode(audio["realtimeInput"]["audio"]["data"].as_str().unwrap())
                .unwrap();
            assert_eq!(bytes.len(), 320); // A 10 ms word, never rejected as too short.
            ws.send(Message::Text(
                json!({"serverContent":{"interimInputTranscription":{"text":"안"}}})
                    .to_string()
                    .into(),
            ))
            .unwrap();
            heard_tx.send(()).unwrap();
            let stop: Value = serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap();
            assert!(stop["realtimeInput"]["activityEnd"].is_object());
            ws.send(Message::Text(
                json!({"serverContent":{"turnComplete":true}})
                    .to_string()
                    .into(),
            ))
            .unwrap();
            std::thread::sleep(Duration::from_millis(50));
            ws.send(Message::Text(json!({"serverContent":{"inputTranscription":{"text":"안녕"},"generationComplete":true}}).to_string().into())).unwrap();
        });
        let config = Provider {
            model: "gemini-3.5-transcribe-live".into(),
            base_url: format!("http://{address}/v1beta"),
        };
        let mut session =
            Session::start("gemini".into(), config, "fixture-key".into(), "ko".into()).unwrap();
        assert!(session.append_pcm16(&[0; 3]).is_err());
        assert!(session.append_pcm16(&[0; 9602]).is_err());
        session.append_pcm16(&[0; 960]).unwrap();
        heard_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        let interim = wait_for(&session, |state| !state.text.is_empty());
        assert_eq!(interim.text, "안");
        assert!(!interim.done);
        session.finish().unwrap();
        session.finish().unwrap();
        assert!(session.append(&[0.1]).is_err());
        let result = wait_for(&session, |state| state.done);
        provider.join().unwrap();
        assert_eq!(result.text, "안녕");
    }

    /// A pause that completes a turn while the microphone is held neither ends
    /// the recording nor finalizes it, and keeps the words before the pause.
    #[test]
    fn a_turn_completed_mid_hold_keeps_recording_and_its_words() {
        for &model in crate::client_provider::models("gemini") {
            mid_hold_turn(model);
        }
    }

    fn mid_hold_turn(model: &'static str) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (paused_tx, paused_rx) = mpsc::channel();
        let provider = std::thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            tcp.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut ws = tungstenite::accept(tcp).unwrap();
            let read = |ws: &mut tungstenite::WebSocket<TcpStream>| -> Value {
                serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap()
            };
            let write = |ws: &mut tungstenite::WebSocket<TcpStream>, value: Value| {
                ws.send(Message::Text(value.to_string().into())).unwrap();
            };
            assert_eq!(read(&mut ws)["setup"]["model"], format!("models/{model}"));
            write(&mut ws, json!({"setupComplete":{}}));
            assert!(read(&mut ws)["realtimeInput"]["activityStart"].is_object());
            assert!(read(&mut ws)["realtimeInput"]["audio"].is_object());
            // The short word only ever arrives as interim, then the pause completes the turn.
            write(
                &mut ws,
                json!({"serverContent":{"interimInputTranscription":{"text":"네"}}}),
            );
            write(
                &mut ws,
                json!({"serverContent":{"generationComplete":true}}),
            );
            write(&mut ws, json!({"serverContent":{"turnComplete":true}}));
            write(
                &mut ws,
                json!({"serverContent":{"interimInputTranscription":{"text":"다음"}}}),
            );
            paused_tx.send(()).unwrap();
            // Speech after the pause is still uploaded within the same activity.
            assert!(read(&mut ws)["realtimeInput"]["audio"].is_object());
            assert!(read(&mut ws)["realtimeInput"]["activityEnd"].is_object());
            // Longer than the grace: the mid-hold completion must not have settled it.
            std::thread::sleep(LATE_GRACE * 2);
            write(
                &mut ws,
                json!({"serverContent":{"inputTranscription":{"text":"다음 말."}}}),
            );
            write(&mut ws, json!({"serverContent":{"turnComplete":true}}));
            std::thread::sleep(LATE_GRACE * 3);
        });
        let config = Provider {
            model: model.into(),
            base_url: format!("http://{address}/v1beta"),
        };
        let mut session =
            Session::start("gemini".into(), config, "fixture-key".into(), "auto".into()).unwrap();
        session.append_pcm16(&[0; 960]).unwrap();
        paused_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        let paused = wait_for(&session, |state| state.text.ends_with("다음"));
        assert_eq!(paused.text, "네 다음");
        assert!(!paused.done);
        session.append_pcm16(&[0; 960]).unwrap();
        session.finish().unwrap();
        let result = wait_for(&session, |state| state.done);
        provider.join().unwrap();
        assert_eq!(result.text, "네 다음 말.");
    }

    /// Gemini limits each connection's lifetime and sends goAway with the time
    /// left first. A long recording keeps streaming and finishes normally.
    #[test]
    fn a_go_away_during_a_long_recording_keeps_streaming_until_the_connection_ends() {
        for &model in crate::client_provider::models("gemini") {
            go_away_warning(model);
        }
    }

    fn go_away_warning(model: &'static str) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (warned_tx, warned_rx) = mpsc::channel();
        let provider = std::thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            tcp.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut ws = tungstenite::accept(tcp).unwrap();
            let read = |ws: &mut tungstenite::WebSocket<TcpStream>| -> Value {
                serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap()
            };
            let write = |ws: &mut tungstenite::WebSocket<TcpStream>, value: Value| {
                ws.send(Message::Text(value.to_string().into())).unwrap();
            };
            assert_eq!(read(&mut ws)["setup"]["model"], format!("models/{model}"));
            write(&mut ws, json!({"setupComplete":{}}));
            assert!(read(&mut ws)["realtimeInput"]["activityStart"].is_object());
            assert!(read(&mut ws)["realtimeInput"]["audio"].is_object());
            write(&mut ws, json!({"goAway":{"timeLeft":"50s"}}));
            write(
                &mut ws,
                json!({"serverContent":{"interimInputTranscription":{"text":"길게"}}}),
            );
            warned_tx.send(()).unwrap();
            // Audio after the warning still arrives in the same activity.
            assert!(read(&mut ws)["realtimeInput"]["audio"].is_object());
            assert!(read(&mut ws)["realtimeInput"]["activityEnd"].is_object());
            write(
                &mut ws,
                json!({"serverContent":{"inputTranscription":{"text":"길게 말함"},"turnComplete":true}}),
            );
            std::thread::sleep(LATE_GRACE * 3);
        });
        let config = Provider {
            model: model.into(),
            base_url: format!("http://{address}/v1beta"),
        };
        let mut session =
            Session::start("gemini".into(), config, "fixture-key".into(), "auto".into()).unwrap();
        session.append_pcm16(&[0; 960]).unwrap();
        warned_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        let warned = wait_for(&session, |state| !state.text.is_empty());
        assert_eq!(warned.text, "길게");
        assert!(!warned.done);
        session.append_pcm16(&[0; 960]).unwrap();
        session.finish().unwrap();
        let result = wait_for(&session, |state| state.done);
        provider.join().unwrap();
        assert_eq!(result.text, "길게 말함");
    }

    /// When the announced end does arrive, the error says why and keeps the preview.
    #[test]
    fn a_connection_closed_after_go_away_reports_expiry_and_keeps_the_preview() {
        for &model in crate::client_provider::models("gemini") {
            go_away_disconnect(model);
        }
    }

    fn closing_provider(model: &'static str, expiry: bool) -> (Provider, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/v1beta", listener.local_addr().unwrap());
        let provider = std::thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            tcp.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut ws = tungstenite::accept(tcp).unwrap();
            let read = |ws: &mut tungstenite::WebSocket<TcpStream>| -> Value {
                serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap()
            };
            let write = |ws: &mut tungstenite::WebSocket<TcpStream>, value: Value| {
                ws.send(Message::Text(value.to_string().into())).unwrap();
            };
            assert_eq!(read(&mut ws)["setup"]["model"], format!("models/{model}"));
            write(&mut ws, json!({"setupComplete":{}}));
            assert!(read(&mut ws)["realtimeInput"]["activityStart"].is_object());
            assert!(read(&mut ws)["realtimeInput"]["audio"].is_object());
            write(
                &mut ws,
                json!({"serverContent":{"interimInputTranscription":{"text":"미리"}}}),
            );
            if expiry {
                write(&mut ws, json!({"goAway":{"timeLeft":"0s"}}));
            }
            ws.close(None).unwrap();
            while ws.read().is_ok() {}
        });
        (Provider { model: model.into(), base_url: base }, provider)
    }

    #[test]
    fn device_session_distinguishes_disconnect_from_expiry_without_losing_preview() {
        for &model in crate::client_provider::models("gemini") {
            for (expiry, reason) in [
                (true, TransportFailure::Expired),
                (false, TransportFailure::Disconnected),
            ] {
                let (config, provider) = closing_provider(model, expiry);
                let mut session =
                    Session::start("gemini".into(), config, "fixture-key".into(), "auto".into()).unwrap();
                session.append_pcm16(&[0; crate::live::MAX_INPUT_SAMPLES * 2]).unwrap();
                let snapshot = wait_until(&session, |state| state.done);
                provider.join().unwrap();
                assert_eq!(snapshot.transport_failure, Some(reason));
                assert_eq!(snapshot.error.as_deref(), Some(crate::client_provider::FAILED));
                assert_eq!(snapshot.text, "미리");
            }
        }
    }

    fn go_away_disconnect(model: &'static str) {
        let (config, provider) = closing_provider(model, true);
        // Still recording: no Finish was queued.
        let (tx, rx) = mpsc::sync_channel(MAX_QUEUE);
        tx.try_send(Input::Audio(vec![0; crate::live::MAX_INPUT_SAMPLES * 2]))
            .unwrap();
        let state = Mutex::new(Transcript::default());
        let error = stream(
            &config,
            "fixture-key",
            "auto",
            crate::RATE,
            rx,
            &state,
            &AtomicBool::new(false),
        )
        .unwrap_err();
        drop(tx);
        provider.join().unwrap();
        assert!(
            error.contains("expired") && error.contains("preview is preserved"),
            "{error}"
        );
        assert_eq!(transport_failure(&error), Some(TransportFailure::Expired));
        assert_eq!(state.lock().unwrap().text(), "미리");
    }

    /// Gemini at `base`: setup, activityStart, `audio` batches (their PCM
    /// bytes are returned), then `during`, activityEnd and each of `after`
    /// following its delay in ms. The socket stays open past the grace.
    fn gemini(
        audio: usize,
        during: Vec<Value>,
        after: Vec<(u64, Value)>,
    ) -> (String, std::thread::JoinHandle<usize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/v1beta", listener.local_addr().unwrap());
        let provider = std::thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            tcp.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut ws = tungstenite::accept(tcp).unwrap();
            let read = |ws: &mut tungstenite::WebSocket<TcpStream>| -> Value {
                serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap()
            };
            let write = |ws: &mut tungstenite::WebSocket<TcpStream>, value: &Value| {
                ws.send(Message::Text(value.to_string().into())).unwrap();
            };
            assert!(read(&mut ws)["setup"].is_object());
            // A slow setup: every queued batch must still be waiting.
            std::thread::sleep(Duration::from_millis(200));
            write(&mut ws, &json!({"setupComplete":{}}));
            assert!(read(&mut ws)["realtimeInput"]["activityStart"].is_object());
            let mut bytes = 0;
            for _ in 0..audio {
                let batch = read(&mut ws);
                bytes += STANDARD
                    .decode(batch["realtimeInput"]["audio"]["data"].as_str().unwrap())
                    .unwrap()
                    .len();
            }
            for event in &during {
                write(&mut ws, event);
            }
            assert!(read(&mut ws)["realtimeInput"]["activityEnd"].is_object());
            for (delay, event) in &after {
                std::thread::sleep(Duration::from_millis(*delay));
                write(&mut ws, event);
            }
            std::thread::sleep(LATE_GRACE * 3);
            bytes
        });
        (base, provider)
    }

    /// Queue `batches` of 100 ms (48 kHz PCM16) and Finish, then transcribe.
    fn transcribe(base: String, batches: usize) -> Result<String, String> {
        let (tx, rx) = mpsc::sync_channel(MAX_QUEUE);
        for _ in 0..batches {
            tx.try_send(Input::Audio(vec![0; crate::live::MAX_INPUT_SAMPLES * 2])).unwrap();
        }
        tx.try_send(Input::Finish).unwrap();
        let config = Provider { model: "gemini-transcribe-live-1".into(), base_url: base };
        let state = Mutex::new(Transcript::default());
        stream(&config, "fixture-key", "auto", crate::RATE, rx, &state, &AtomicBool::new(false))?;
        let text = state.lock().unwrap().text();
        Ok(text)
    }

    #[test]
    fn a_short_word_heard_only_as_interim_survives_generation_complete() {
        let (base, provider) = gemini(
            1,
            vec![json!({"serverContent":{"interimInputTranscription":{"text":"네"}}})],
            vec![(0, json!({"serverContent":{"generationComplete":true}}))],
        );
        assert_eq!(transcribe(base, 1).unwrap(), "네");
        provider.join().unwrap();
    }

    #[test]
    fn final_text_after_turn_completion_replaces_the_interim_within_the_grace() {
        let (base, provider) = gemini(
            1,
            vec![json!({"serverContent":{"interimInputTranscription":{"text":"hel"}}})],
            vec![
                (0, json!({"serverContent":{"generationComplete":true}})),
                (0, json!({"serverContent":{"turnComplete":true}})),
                (LATE_GRACE.as_millis() as u64 / 3, json!({"serverContent":{"inputTranscription":{"text":"Hello."}}})),
            ],
        );
        assert_eq!(transcribe(base, 1).unwrap(), "Hello.");
        provider.join().unwrap();
    }

    #[test]
    fn the_queue_holds_whole_connection_and_setup_intervals_of_audio_and_the_tail() {
        // Every 100 ms batch of both intervals, the codec tail, then Finish.
        let batches = ((CONNECT_TIMEOUT + SETUP_TIMEOUT).as_millis() / 100) as usize + 1;
        assert_eq!(batches + 1, MAX_QUEUE);
        assert!(
            CONNECT_TIMEOUT >= Duration::from_secs(12) && SETUP_TIMEOUT >= Duration::from_secs(12)
        );
        let (base, provider) = gemini(
            batches,
            vec![],
            vec![(0, json!({"serverContent":{"inputTranscription":{"text":"done"},"generationComplete":true}}))],
        );
        assert_eq!(transcribe(base, batches).unwrap(), "done");
        // 48 -> 16 kHz: a third of the samples, none lost while setup ran.
        let samples = batches * crate::live::MAX_INPUT_SAMPLES;
        assert_eq!(provider.join().unwrap(), samples.div_ceil(3) * 2);
    }

    /// A session whose worker has not drained anything yet, as during setup.
    fn stalled(capacity: usize) -> (Session, mpsc::Receiver<Input>) {
        let (tx, rx) = mpsc::sync_channel(capacity);
        let session = Session {
            tx,
            state: Arc::new(Mutex::new(Transcript::default())),
            canceled: Arc::new(AtomicBool::new(false)),
            samples: 0,
            finishing: false,
            finish_pending: AtomicBool::new(false),
        };
        (session, rx)
    }

    #[test]
    fn stop_into_a_full_queue_keeps_the_recording_and_later_snapshots_finish_it() {
        let (mut session, rx) = stalled(2);
        session.append_pcm16(&[0; 9600]).unwrap();
        session.append_pcm16(&[0; 64]).unwrap();
        session
            .finish()
            .expect("an accepted recording is not failed");
        session.finish().unwrap();
        assert!(!session.canceled.load(Ordering::Acquire));
        assert!(
            session.append_pcm16(&[0; 2]).is_err(),
            "no audio after Stop"
        );
        for _ in 0..20 {
            // The UI polls while the queue is still full: never blocking, never failing.
            let started = Instant::now();
            let snapshot = session.snapshot();
            assert!(started.elapsed() < Duration::from_millis(50));
            assert!(!snapshot.done);
            assert_eq!(snapshot.error, None);
        }
        assert!(!session.canceled.load(Ordering::Acquire));
        // Nothing was dropped, and Finish waits behind the audio.
        assert!(matches!(rx.try_recv(), Ok(Input::Audio(pcm)) if pcm.len() == 9600));
        assert!(matches!(rx.try_recv(), Ok(Input::Audio(pcm)) if pcm.len() == 64));
        assert!(rx.try_recv().is_err());
        // The worker made room: one snapshot delivers Finish, exactly once.
        session.snapshot();
        assert!(matches!(rx.try_recv(), Ok(Input::Finish)));
        session.snapshot();
        session.snapshot();
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn audio_beyond_the_bounded_queue_fails_loudly_instead_of_dropping() {
        let (mut session, _rx) = stalled(1);
        session.append_pcm16(&[0; 9600]).unwrap();
        assert_eq!(session.append_pcm16(&[0; 9600]), Err(FAILED.into()));
        assert!(session.canceled.load(Ordering::Acquire));
    }

    /// A full queue during a slow setup: every batch and the Stop still reach
    /// the provider once it is ready, and the transcript completes.
    #[test]
    fn a_full_queue_at_stop_still_transcribes_after_a_slow_setup() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (queued_tx, queued_rx) = mpsc::channel::<()>();
        let batches = MAX_QUEUE;
        let provider = std::thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            tcp.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut ws = tungstenite::accept(tcp).unwrap();
            let read = |ws: &mut tungstenite::WebSocket<TcpStream>| -> Value {
                serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap()
            };
            assert!(read(&mut ws)["setup"].is_object());
            // Setup completes only once the client has filled the queue and stopped.
            queued_rx.recv_timeout(Duration::from_secs(10)).unwrap();
            ws.send(Message::Text(
                json!({"setupComplete":{}}).to_string().into(),
            ))
            .unwrap();
            assert!(read(&mut ws)["realtimeInput"]["activityStart"].is_object());
            for _ in 0..batches {
                assert!(read(&mut ws)["realtimeInput"]["audio"].is_object());
            }
            assert!(read(&mut ws)["realtimeInput"]["activityEnd"].is_object());
            ws.send(Message::Text(
                json!({"serverContent":{"inputTranscription":{"text":"done"},"turnComplete":true}})
                    .to_string()
                    .into(),
            ))
            .unwrap();
            std::thread::sleep(LATE_GRACE * 3);
        });
        let config = Provider {
            model: "gemini-transcribe-live-1".into(),
            base_url: format!("http://{address}/v1beta"),
        };
        let mut session =
            Session::start("gemini".into(), config, "fixture-key".into(), "auto".into()).unwrap();
        for _ in 0..batches {
            session.append_pcm16(&[0; 9600]).unwrap();
        }
        session.finish().unwrap();
        for _ in 0..5 {
            let snapshot = session.snapshot();
            assert!(!snapshot.done && snapshot.error.is_none());
        }
        queued_tx.send(()).unwrap();
        let result = wait_for(&session, |state| state.done);
        provider.join().unwrap();
        assert_eq!(result.text, "done");
    }

    fn wait_for(session: &Session, ready: impl Fn(&Snapshot) -> bool) -> Snapshot {
        wait_until(session, |snapshot| {
            assert_eq!(snapshot.error, None);
            ready(snapshot)
        })
    }

    fn wait_until(session: &Session, ready: impl Fn(&Snapshot) -> bool) -> Snapshot {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let snapshot = session.snapshot();
            if ready(&snapshot) {
                return snapshot;
            }
            assert!(Instant::now() < deadline, "no transcription update");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn device_session_rejects_batch_models_and_bad_keys_before_network_io() {
        for (name, model) in [
            ("openrouter", "openai/gpt-transcribe"),
            ("gemini", "gemini-2.5-flash"),
            ("openai", "whisper-1"),
        ] {
            assert_eq!(
                Session::new(name, model, "fixture", "auto")
                    .err()
                    .as_deref(),
                Some(MODEL)
            );
        }
        assert_eq!(
            Session::new("openai", "gpt-live-transcribe", "bad\nkey", "auto")
                .err()
                .as_deref(),
            Some(BAD_KEY)
        );
    }

    #[test]
    fn openai_device_session_receives_deltas_while_mic_is_open() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let provider = std::thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            tcp.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut ws = tungstenite::accept(tcp).unwrap();
            let read = |ws: &mut tungstenite::WebSocket<TcpStream>| -> Value {
                serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap()
            };
            assert_eq!(read(&mut ws)["type"], "session.update");
            ws.send(Message::Text(
                json!({"type":"session.updated"}).to_string().into(),
            ))
            .unwrap();
            assert_eq!(read(&mut ws)["type"], "input_audio_buffer.append");
            ws.send(Message::Text(json!({"type":"conversation.item.input_audio_transcription.delta","item_id":"a","delta":"hel"}).to_string().into())).unwrap();
            assert_eq!(read(&mut ws)["type"], "input_audio_buffer.commit");
            ws.send(Message::Text(json!({"type":"conversation.item.input_audio_transcription.completed","item_id":"a","transcript":"Hello!"}).to_string().into())).unwrap();
        });
        let config = Provider {
            model: "gpt-live-transcribe".into(),
            base_url: format!("http://{address}/v1"),
        };
        let mut session =
            Session::start("openai".into(), config, "fixture-key".into(), "en".into()).unwrap();
        assert!(session.append(&[f32::NAN]).is_err());
        assert!(session.append(&[0.; 4801]).is_err());
        session.append(&[0.2; 4800]).unwrap();
        let partial = wait_for(&session, |state| !state.text.is_empty());
        assert_eq!(partial.text, "hel");
        assert!(!partial.done);
        session.finish().unwrap();
        let result = wait_for(&session, |state| state.done);
        assert_eq!(result.text, "Hello!");
        provider.join().unwrap();
    }

    /// Mirrors `dictation_smoke.gd::direct_openai`: duplicate `finish()` sends
    /// one commit, completion delivers the final transcript, and dropping
    /// (canceling) after `finish()` suppresses a late completion.
    #[test]
    fn openai_device_session_honors_duplicate_finish_and_cancel_after_finish() {
        for abort in [false, true] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let (committed_tx, committed_rx) = mpsc::channel();
            let (canceled_tx, canceled_rx) = mpsc::channel();
            let provider = std::thread::spawn(move || {
                let (tcp, _) = listener.accept().unwrap();
                tcp.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                let mut ws = tungstenite::accept(tcp).unwrap();
                let read = |ws: &mut tungstenite::WebSocket<TcpStream>| -> Value {
                    serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap()
                };
                assert_eq!(read(&mut ws)["type"], "session.update");
                ws.send(Message::Text(
                    json!({"type":"session.updated"}).to_string().into(),
                ))
                .unwrap();
                assert_eq!(read(&mut ws)["type"], "input_audio_buffer.append");
                ws.send(Message::Text(
                    json!({"type":"conversation.item.input_audio_transcription.delta","item_id":"a","delta":"draft"})
                        .to_string()
                        .into(),
                ))
                .unwrap();
                assert_eq!(read(&mut ws)["type"], "input_audio_buffer.commit");
                committed_tx.send(()).unwrap();
                if abort {
                    canceled_rx.recv_timeout(Duration::from_secs(3)).unwrap();
                    let _ = ws.send(Message::Text(
                        json!({"type":"conversation.item.input_audio_transcription.completed","item_id":"a","transcript":"final words"})
                            .to_string()
                            .into(),
                    ));
                } else {
                    ws.send(Message::Text(
                        json!({"type":"conversation.item.input_audio_transcription.completed","item_id":"a","transcript":"final words"})
                            .to_string()
                            .into(),
                    ))
                    .unwrap();
                }
                // Duplicate `finish()` must never emit a second commit.
                let extra = ws.read().ok().and_then(|msg| msg.into_text().ok());
                assert!(
                    !extra.as_deref().is_some_and(|text| text.contains("input_audio_buffer.commit")),
                    "duplicate finish sent a second commit: {extra:?}"
                );
            });
            let config = Provider {
                model: "gpt-live-transcribe".into(),
                base_url: format!("http://{address}/v1"),
            };
            let mut session =
                Session::start("openai".into(), config, "fixture-key".into(), "en".into()).unwrap();
            session.append(&[0.2; 4800]).unwrap();
            let partial = wait_for(&session, |state| state.text == "draft");
            assert!(!partial.done);
            session.finish().unwrap();
            session.finish().unwrap();
            committed_rx.recv_timeout(Duration::from_secs(3)).unwrap();
            if abort {
                let state = Arc::clone(&session.state);
                drop(session);
                let deadline = Instant::now() + Duration::from_secs(3);
                while !state.lock().unwrap().done {
                    assert!(Instant::now() < deadline, "canceled worker did not exit");
                    std::thread::sleep(Duration::from_millis(5));
                }
                canceled_tx.send(()).unwrap();
                provider.join().unwrap();
                let transcript = state.lock().unwrap();
                assert_eq!(transcript.text(), "draft");
                assert_eq!(transcript.error, None);
            } else {
                let result = wait_for(&session, |state| state.done);
                assert_eq!(result.text, "final words");
                assert_eq!(result.error, None);
                drop(session);
                provider.join().unwrap();
            }
        }
    }
}
