//! Shared session messages over private IPC or an authenticated, encrypted
//! WebSocket/WSS.
//!
//! After the OPAQUE login every network message is a channel record keyed by
//! that login, so no network path, TLS or VPN is required for
//! confidentiality.
//!
//! Passwords stay in OPAQUE's zeroizing client state and are never persisted.
use crate::auth;
use crate::ipc::{self, Packet};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs, io,
    net::{TcpStream, ToSocketAddrs},
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tungstenite::{
    Message, WebSocket,
    client::IntoClientRequest,
    protocol::{CloseFrame, WebSocketConfig},
    stream::MaybeTlsStream,
};

/// Delay after an unsuccessful redial. Losing an established link gets an immediate attempt.
pub fn reconnect_delay(failures: u32) -> Duration {
    Duration::from_millis((250_u64 << failures.min(7)).min(30_000))
}

/// Only transport loss is automatically retried. Authentication and protocol failures
/// need attention, including a rejected credential or a new second-factor requirement.
pub fn interrupted_login(error: &anyhow::Error) -> bool {
    // A host that resolved before and doesn't now is a network outage (a
    // phone between networks, or a backgrounded app cut off), not a typo.
    if error.chain().any(|cause| cause.is::<Unresolved>()) {
        return true;
    }
    if let Some(error) = error.chain().find_map(|cause| cause.downcast_ref::<io::Error>()) {
        return matches!(error.kind(), io::ErrorKind::ConnectionRefused | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted | io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
            | io::ErrorKind::UnexpectedEof | io::ErrorKind::BrokenPipe | io::ErrorKind::NotConnected
            | io::ErrorKind::NetworkUnreachable | io::ErrorKind::HostUnreachable);
    }
    matches!(error.downcast_ref::<tungstenite::Error>(), Some(tungstenite::Error::ConnectionClosed
        | tungstenite::Error::AlreadyClosed
        | tungstenite::Error::Protocol(tungstenite::error::ProtocolError::ResetWithoutClosingHandshake | tungstenite::error::ProtocolError::HandshakeIncomplete)))
}

/// The server or the password check turned the login down: trying again
/// with the same password can't help.
#[derive(Debug)]
pub struct Rejected(String);

impl std::fmt::Display for Rejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Rejected {}

/// Whether a login failed on its credentials rather than on the network.
pub fn rejected_login(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| cause.is::<Rejected>())
}

/// The server speaks another protocol version (RemoteConnection's ready
/// check): both devices need the same Graffitty.
#[derive(Debug)]
pub struct IncompatibleProtocol {
    pub server: String,
    pub app: u64,
}

impl std::fmt::Display for IncompatibleProtocol {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Server protocol {} is incompatible with app protocol {}. Update Graffitty on both devices.", self.server, self.app)
    }
}

impl std::error::Error for IncompatibleProtocol {}

/// The remote host name didn't resolve to an address.
#[derive(Debug)]
pub struct Unresolved(io::Error);

impl std::fmt::Display for Unresolved {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Resolve remote host: {}", self.0)
    }
}

impl std::error::Error for Unresolved {}

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const AUTH_TIMEOUT: Duration = Duration::from_secs(30);
use graffitty_protocol::DEFAULT_REMOTE_PORT;
pub type Socket = WebSocket<MaybeTlsStream<TcpStream>>;

pub enum ClientTransport {
    Local(ipc::Peer),
    Network(Box<NetworkPeer>),
}

pub enum Readiness {
    Local(ipc::Readiness),
    Network(TcpStream, Option<crate::video_datagram::DatagramReadiness>, Arc<Mutex<Instant>>),
}
impl Readiness {
    pub fn is_ready(&self) -> bool {
        match self {
            Self::Local(peer) => peer.is_ready(),
            Self::Network(stream, datagrams, probe_due) => {
                // Losing a VPN route can leave TCP silent indefinitely.
                if Instant::now() >= *probe_due.lock().unwrap() {
                    return true;
                }
                if datagrams.as_ref().is_some_and(|d| d.is_ready()) {
                    return true;
                }
                match stream.peek(&mut [0]) {
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => false,
                    _ => true,
                }
            }
        }
    }
}

impl ClientTransport {
    pub fn readiness(&self) -> Result<Readiness> {
        Ok(match self {
            Self::Local(peer) => Readiness::Local(peer.readiness()?),
            Self::Network(peer) => Readiness::Network(
                tcp(&peer.socket)?.try_clone()?,
                peer.video_datagrams.as_ref().map(|d| d.readiness()),
                peer.probe_due.clone(),
            ),
        })
    }
    pub fn local_peer_pid(&self) -> Option<u32> {
        match self { Self::Local(peer) => peer.local_peer_pid(), Self::Network(_) => None }
    }
    pub fn send(&mut self, packet: Packet) -> io::Result<()> {
        match self {
            Self::Local(peer) => peer.send(packet),
            Self::Network(peer) => peer.send(packet),
        }
    }

    pub fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Local(peer) => peer.flush(),
            Self::Network(peer) => {
                let result = peer.socket.flush().map_err(socket_error);
                peer.write_pending = result.as_ref().is_err_and(|e| e.kind() == io::ErrorKind::WouldBlock);
                result
            }
        }
    }

    pub fn read(&mut self) -> io::Result<Packet> {
        match self {
            Self::Local(peer) => peer.read(),
            Self::Network(peer) => peer.read(),
        }
    }

    /// A send or automatic pong during read can occur after the poll's initial flush.
    pub fn needs_flush(&self) -> bool {
        match self {
            Self::Local(peer) => peer.pending_bytes() != 0,
            Self::Network(peer) => peer.write_pending,
        }
    }

    /// Internal WebSocket work can remain even when the TCP socket is no longer readable.
    pub fn needs_poll(&self) -> bool {
        self.needs_flush() || matches!(self, Self::Network(peer) if peer.read_yielded)
    }

    pub fn is_remote(&self) -> bool {
        matches!(self, Self::Network(_))
    }

    /// Local connections only; see `ipc::Peer::relay_reads`.
    pub fn relay_reads(&mut self) -> io::Result<()> {
        match self { Self::Local(peer) => peer.relay_reads(), Self::Network(_) => Ok(()) }
    }

    /// The ready message that ended a network sign-in: the server's identity
    /// and what it offers.
    pub fn remote_ready(&self) -> &Value {
        match self { Self::Network(peer) => &peer.ready, Self::Local(_) => &Value::Null }
    }

    /// How a remote connection's chromium video travels, for the status
    /// line's WS fallback warning. Local connections share GPU textures and
    /// return `None`.
    pub fn video_transport(&self, streaming: bool) -> Option<Value> {
        match self {
            Self::Network(peer) => Some(peer.video_transport(streaming)),
            Self::Local(_) => None,
        }
    }
}

/// A WebSocket that carries only encrypted channel records. Plaintext, forged,
/// replayed or reordered records end the connection.
pub struct NetworkPeer {
    socket: Socket,
    channel: auth::Channel,
    failed: bool,
    ready: Value,
    probe_due: Arc<Mutex<Instant>>,
    awaiting_pong: bool,
    write_pending: bool,
    read_yielded: bool,
    /// After delivering UDP video, service ready reliable input before another frame.
    prefer_websocket: bool,
    /// Optional UDP chromium video datagram link offered in `ready`.
    video_datagrams: Option<crate::video_datagram::VideoDatagramLink>,
    /// The owner's offered `(host, port)` for UDP video, if any.
    video_offer: Option<(std::net::IpAddr, u16)>,
}

const PROBE_INTERVAL: Duration = Duration::from_secs(5);
const PONG_TIMEOUT: Duration = Duration::from_secs(10);

impl NetworkPeer {
    pub fn new(socket: Socket, channel: auth::Channel) -> Self {
        Self {
            socket,
            channel,
            failed: false,
            ready: Value::Null,
            probe_due: Arc::new(Mutex::new(Instant::now() + PROBE_INTERVAL)),
            awaiting_pong: false,
            write_pending: false,
            read_yielded: false,
            prefer_websocket: false,
            video_datagrams: None,
            video_offer: None,
        }
    }

    /// Starts the UDP video datagram receiver when `ready` offered one.
    fn start_video_datagrams(&mut self, offer: &Value, key: &auth::Key) {
        let Some(port) = offer["port"].as_u64().and_then(|p| u16::try_from(p).ok()).filter(|&p| p > 0) else {
            return;
        };
        let Some(ssrc) = offer["ssrc"].as_u64().and_then(|s| u32::try_from(s).ok()) else {
            return;
        };
        let Ok(host) = tcp(&self.socket).and_then(|s| Ok(s.peer_addr()?.ip())) else {
            return;
        };
        self.video_offer = Some((host, port));
        if let Ok(link) = crate::video_datagram::VideoDatagramLink::start(
            key.datagram(auth::Role::Client),
            host,
            port,
            ssrc,
        ) {
            self.video_datagrams = Some(link);
        }
    }

    /// RemoteConnection.video_transport: reports `"datagram"` or `"websocket"`
    /// with fallback reason `"unoffered"`, `"unavailable"`, `"no_reply"`, or `"stopped"`.
    pub fn video_transport(&self, streaming: bool) -> Value {
        let mut result = json!({"streaming": streaming, "transport": "websocket"});
        if let Some((host, port)) = self.video_offer {
            let address = match host {
                std::net::IpAddr::V6(_) => format!("[{host}]:{port}"),
                std::net::IpAddr::V4(_) => format!("{host}:{port}"),
            };
            result["address"] = json!(address);
        }
        let Some(link) = &self.video_datagrams else {
            result["reason"] = json!(if self.video_offer.is_some() { "unavailable" } else { "unoffered" });
            return result;
        };
        let status = link.status();
        if status.confirmed {
            result["transport"] = json!("datagram");
        } else {
            result["reason"] = json!(if status.confirmed_once { "stopped" } else { "no_reply" });
        }
        result["round_trip_ms"] = json!(status.round_trip.map_or(-1.0, |rtt| rtt.as_secs_f64() * 1000.0));
        result["frames"] = json!(status.stats.frames);
        result["recovered"] = json!(status.stats.recovered);
        result["nacked"] = json!(status.stats.nacked);
        result["abandoned"] = json!(status.stats.abandoned);
        result
    }

    /// Called after draining received frames, including on the first poll after sleep.
    pub(crate) fn check_liveness(&mut self) -> io::Result<()> {
        let now = Instant::now();
        let mut due = self.probe_due.lock().unwrap();
        if now < *due {
            return Ok(());
        }
        if self.awaiting_pong {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "Remote server heartbeat timed out"));
        }
        match self.socket.send(Message::Ping(b"gft-controller".as_slice().into())) {
            Ok(()) => {}
            Err(tungstenite::Error::Io(e)) if e.kind() == io::ErrorKind::WouldBlock => {
                self.write_pending = true;
            }
            Err(e) => return Err(socket_error(e)),
        }
        self.awaiting_pong = true;
        *due = now + PONG_TIMEOUT;
        Ok(())
    }

    fn send(&mut self, packet: Packet) -> io::Result<()> {
        if self.failed {
            return Err(io::Error::new(io::ErrorKind::NotConnected, "Encrypted connection failed"));
        }
        let (kind, bytes) = match packet {
            Packet::Text(bytes) => (auth::Kind::Text, bytes),
            Packet::Binary(bytes) => (auth::Kind::Binary, bytes),
        };
        if bytes.len() > ipc::MAX_PACKET {
            return Err(io::Error::other("Session output limit reached"));
        }
        let record = self.channel.seal(kind, &bytes).map_err(io::Error::other)?;
        // Tungstenite owns a message once it reports WouldBlock; it is
        // queued for flush. Retrying send here would duplicate input.
        match self.socket.send(Message::Binary(record.into())) {
            Err(tungstenite::Error::Io(error)) if error.kind() == io::ErrorKind::WouldBlock => {
                self.write_pending = true;
                Ok(())
            }
            Err(error) => {
                // A numbered record that was never queued breaks the sequence.
                self.failed = true;
                Err(socket_error(error))
            }
            Ok(()) => Ok(()),
        }
    }

    fn read(&mut self) -> io::Result<Packet> {
        if self.failed {
            return Err(io::Error::new(io::ErrorKind::NotConnected, "Encrypted connection failed"));
        }
        if self.video_datagrams.is_none() { return self.read_websocket(); }
        if self.prefer_websocket {
            match self.read_websocket() {
                Ok(packet) => {
                    self.prefer_websocket = false;
                    return Ok(packet);
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    return self.read_datagram()?.ok_or(error);
                }
                Err(error) => return Err(error),
            }
        }
        if let Some(packet) = self.read_datagram()? {
            self.prefer_websocket = true;
            return Ok(packet);
        }
        self.read_websocket()
    }

    fn read_datagram(&mut self) -> io::Result<Option<Packet>> {
        if let Some(link) = &self.video_datagrams {
            let changed = link.take_status_changed();
            let abandoned = link.take_abandoned();
            for (session, frame) in abandoned {
                let ack = json!({"type": "chromium_ack", "session": session, "frame": frame});
                self.send(Packet::Text(ack.to_string().into_bytes()))?;
                let reset = json!({"type": "chromium_video_reset", "session": session});
                self.send(Packet::Text(reset.to_string().into_bytes()))?;
            }
            if changed {
                return Ok(Some(Packet::Text(br#"{"type":"video_transport_changed"}"#.to_vec())));
            }
            if let Some((bytes, held_ms)) = self.video_datagrams.as_ref().and_then(|l| l.pop_message_held_ms()) {
                // Only chromium video uses this link; never let other message
                // types bypass WebSocket authentication/checks.
                if let Ok((mut header, payload)) = graffitty_protocol::unpack(&bytes, ipc::MAX_PACKET)
                    && header["type"] == "chromium"
                {
                    if held_ms > 0 {
                        header["datagram_held_ms"] = json!(held_ms);
                        if let Ok(repacked) = graffitty_protocol::pack(&header, payload) {
                            return Ok(Some(Packet::Binary(repacked)));
                        }
                    }
                    return Ok(Some(Packet::Binary(bytes)));
                }
            }
        }
        Ok(None)
    }

    fn read_websocket(&mut self) -> io::Result<Packet> {
        self.read_yielded = false;
        for _ in 0..32 {
            // Drain queued replies before checking the deadline on resume.
            let message = match self.socket.read().map_err(socket_error) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    self.check_liveness()?;
                    return Err(e);
                }
                result => result?,
            };
            match message {
                Message::Binary(record) => {
                    let (kind, bytes) = self.channel.open(&record).map_err(|error| {
                        self.failed = true;
                        io::Error::new(io::ErrorKind::InvalidData, error)
                    })?;
                    return Ok(match kind {
                        auth::Kind::Text => Packet::Text(bytes),
                        auth::Kind::Binary => Packet::Binary(bytes),
                    });
                }
                Message::Text(_) => {
                    self.failed = true;
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "Unencrypted message on an encrypted connection",
                    ));
                }
                Message::Close(frame) => {
                    return Err(io::Error::new(io::ErrorKind::ConnectionAborted, closed(frame)));
                }
                // Ping is answered by Tungstenite, including when a flush
                // has to wait until the next frame's nonblocking poll.
                Message::Pong(data) if data.as_ref() == b"gft-controller" => {
                    if self.awaiting_pong {
                        self.awaiting_pong = false;
                        *self.probe_due.lock().unwrap() = Instant::now() + PROBE_INTERVAL;
                    }
                }
                Message::Ping(_) => self.write_pending = true,
                Message::Pong(_) | Message::Frame(_) => {}
            }
        }
        // Control-only traffic still consumes UI time. Tungstenite may already
        // have the next record buffered, so the client must poll once more.
        self.read_yielded = true;
        Err(io::ErrorKind::WouldBlock.into())
    }
}

fn closed(frame: Option<CloseFrame>) -> String {
    frame
        .map(|f| f.reason.to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Remote server disconnected".into())
}

fn socket_error(error: tungstenite::Error) -> io::Error {
    match error {
        tungstenite::Error::Io(error) => error,
        tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed => {
            io::Error::new(io::ErrorKind::NotConnected, "Remote server disconnected")
        }
        // A peer (or a phone's network) dropping the socket mid-stream: a lost
        // link, retried like a reset TCP connection.
        tungstenite::Error::Protocol(tungstenite::error::ProtocolError::ResetWithoutClosingHandshake) => {
            io::Error::new(io::ErrorKind::ConnectionReset, "Remote server disconnected")
        }
        tungstenite::Error::WriteBufferFull(_) => io::Error::other("Session output limit reached"),
        error => io::Error::other(error.to_string()),
    }
}

fn tcp(socket: &Socket) -> Result<&TcpStream> {
    match socket.get_ref() {
        MaybeTlsStream::Plain(stream) => Ok(stream),
        #[cfg(not(target_os = "android"))]
        MaybeTlsStream::NativeTls(stream) => Ok(stream.get_ref()),
        #[cfg(target_os = "android")]
        MaybeTlsStream::Rustls(stream) => Ok(&stream.sock),
        _ => bail!("Unsupported TLS stream"),
    }
}

fn connect(url: &str) -> Result<Socket> {
    let request = validated_request(url)?;
    let uri = request.uri();
    let host = uri
        .host()
        .context("Missing remote host")?
        .trim_start_matches('[')
        .trim_end_matches(']');
    let port = uri
        .port_u16()
        .unwrap_or(if uri.scheme_str() == Some("wss") {
            443
        } else {
            80
        });
    let mut stream = None;
    let mut last_error = None;
    let started = Instant::now();
    for address in (host, port).to_socket_addrs().map_err(Unresolved)? {
        let Some(remaining) = CONNECT_TIMEOUT.checked_sub(started.elapsed()) else {
            break;
        };
        match TcpStream::connect_timeout(&address, remaining) {
            Ok(connected) => {
                stream = Some(connected);
                break;
            }
            Err(error) => last_error = Some(error),
        }
    }
    let stream = stream.ok_or_else(|| last_error.unwrap_or_else(||
        io::Error::new(io::ErrorKind::TimedOut, "Connection timed out")))?;
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(CONNECT_TIMEOUT))?;
    stream.set_write_timeout(Some(CONNECT_TIMEOUT))?;
    let limit = ipc::MAX_PACKET + auth::CHANNEL_OVERHEAD;
    let config = WebSocketConfig::default()
        .write_buffer_size(0)
        .max_write_buffer_size(ipc::MAX_PENDING)
        .max_message_size(Some(limit))
        .max_frame_size(Some(limit));
    // Native TLS validates hostname and the platform trust chain; there is no
    // insecure-certificate fallback and WSS is never downgraded to plaintext.
    // Plain ws:// is still encrypted end to end by the login's channel.
    let (socket, _) = tungstenite::client_tls_with_config(request, stream, Some(config), None)
        .map_err(|failure| match failure {
            // The blocking socket's read/write deadline can expire mid-upgrade.
            tungstenite::HandshakeError::Interrupted(_) => io::Error::new(
                io::ErrorKind::TimedOut, "WebSocket upgrade timed out").into(),
            tungstenite::HandshakeError::Failure(error) => error,
        })
        .context("WebSocket handshake failed")?;
    tcp(&socket)?.set_read_timeout(Some(AUTH_TIMEOUT))?;
    Ok(socket)
}

/// Accept a host[:port] at the UI boundary and keep one explicit server URL.
/// Explicit WSS endpoints retain HTTPS's standard port for TLS proxies.
pub fn normalize_server_url(url: &str) -> Result<String> {
    ensure!(
        url.len() <= 4096 && !url.chars().any(char::is_control),
        "Invalid remote URL"
    );
    let address = url.trim();
    ensure!(!address.is_empty(), "Enter a server address");
    let expanded = if address.contains("://") {
        address.to_owned()
    } else if address.parse::<std::net::Ipv6Addr>().is_ok() {
        format!("ws://[{address}]")
    } else {
        format!("ws://{address}")
    };
    let uri: tungstenite::http::Uri = expanded.parse().context("Invalid server address")?;
    ensure!(
        matches!(uri.scheme_str(), Some("ws" | "wss")),
        "Use ws:// or wss://"
    );
    ensure!(
        !uri
            .authority()
            .is_some_and(|a| a.as_str().contains('@')),
        "Enter the password separately from the URL"
    );
    let authority = uri.authority().context("Missing remote host")?;
    ensure!(!authority.host().is_empty(), "Missing remote host");
    let suffix = authority.as_str().strip_prefix(authority.host()).unwrap_or("");
    ensure!(suffix.is_empty() || (suffix.starts_with(':') && authority.port_u16().is_some()), "Invalid server port");
    ensure!(!authority.as_str().ends_with(':') && (authority.port().is_none() || authority.port_u16().is_some_and(|port| port > 0)), "Invalid server port");
    let authority = if authority.port().is_none() && uri.scheme_str() == Some("ws") {
        format!("{authority}:{DEFAULT_REMOTE_PORT}")
    } else {
        authority.to_string()
    };
    let path = uri.path_and_query().map(|path| path.as_str()).unwrap_or("");
    let normalized = format!("{}://{authority}{}", uri.scheme_str().unwrap(), if path == "/" { "" } else { path });
    ensure!(normalized.len() <= 4096, "Invalid remote URL");
    Ok(normalized)
}

/// Validate the single destination argument passed to OpenSSH, preserving
/// the spelling of config aliases, usernames, and scoped IPv6 addresses.
pub fn validate_ssh_destination(destination: &str) -> Result<()> {
    let (user, host) = match destination.split_once('@') {
        Some((user, host)) => (Some(user), host),
        None => (None, destination),
    };
    let valid_user = user.is_none_or(|name| {
        !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || "._-\\$+".contains(c))
    });
    let valid_name = |name: &str| {
        !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || "._-".contains(c))
    };
    let valid_host = if host.contains(':') {
        let address = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(host);
        let (ip, scope) = address.split_once('%').unwrap_or((address, ""));
        ip.parse::<std::net::Ipv6Addr>().is_ok() && (!address.contains('%') || valid_name(scope))
    } else {
        valid_name(host) && !host.starts_with('-')
    };
    ensure!(destination.len() <= 1024 && !destination.starts_with('-') && valid_user && valid_host,
        "Use an SSH hostname, user@host, or ~/.ssh/config alias");
    Ok(())
}

pub fn validate_ssh_session(session: &str) -> Result<()> {
    let valid = if let Some(id) = session.strip_prefix('$') {
        !id.starts_with('0') && id.bytes().all(|b| b.is_ascii_digit()) && id.parse::<u64>().is_ok()
    } else {
        session.len() <= 64 && session.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    ensure!(valid, "Use a session name or a stable session ID such as $1");
    Ok(())
}

fn saved_url(url: &str) -> Result<String> {
    if let Some(destination) = url.strip_prefix("ssh://") {
        validate_ssh_destination(destination)?;
        return Ok(url.to_owned());
    }
    normalize_server_url(url)
}

fn validated_request(url: &str) -> Result<tungstenite::handshake::client::Request> {
    let request = normalize_server_url(url)?.into_client_request().context("Invalid WebSocket URL")?;
    Ok(request)
}

/// The login exchange: plaintext until the password is verified, then the
/// encrypted channel for everything, including the Telegram code.
struct Handshake {
    socket: Socket,
    channel: Option<auth::Channel>,
}

fn auth_time_left(deadline: Instant) -> Result<Duration> {
    let left = deadline.saturating_duration_since(Instant::now());
    ensure!(!left.is_zero(), "Authentication timed out");
    Ok(left.min(AUTH_TIMEOUT))
}

impl Handshake {
    fn send_json(&mut self, value: &Value, deadline: Instant) -> Result<()> {
        tcp(&self.socket)?.set_write_timeout(Some(auth_time_left(deadline)?))?;
        let text = value.to_string();
        let message = match &mut self.channel {
            Some(channel) => Message::Binary(
                channel
                    .seal(auth::Kind::Text, text.as_bytes())
                    .map_err(anyhow::Error::msg)?
                    .into(),
            ),
            None => Message::Text(text.into()),
        };
        self.socket.send(message)?;
        Ok(())
    }

    fn read_json(&mut self, deadline: Instant) -> Result<Value> {
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            ensure!(!left.is_zero(), "Authentication timed out");
            tcp(&self.socket)?.set_read_timeout(Some(left.min(AUTH_TIMEOUT)))?;
            let text = match (self.socket.read()?, &mut self.channel) {
                (Message::Text(text), None) => text.as_bytes().to_vec(),
                (Message::Binary(record), Some(channel)) => {
                    match channel.open(&record).map_err(anyhow::Error::msg)? {
                        (auth::Kind::Text, text) => text,
                        _ => bail!("Unexpected binary data before authentication"),
                    }
                }
                (Message::Close(frame), _) => {
                    use tungstenite::protocol::frame::coding::CloseCode;
                    if frame.as_ref().is_none_or(|f| matches!(f.code, CloseCode::Away | CloseCode::Restart | CloseCode::Again)) {
                        return Err(io::Error::new(io::ErrorKind::ConnectionAborted, closed(frame)).into());
                    }
                    bail!("{}", closed(frame));
                }
                (Message::Ping(_) | Message::Pong(_), _) => continue,
                (Message::Text(_), Some(_)) => {
                    bail!("Unencrypted message after the password was verified")
                }
                _ => bail!("Unexpected binary data before authentication"),
            };
            return serde_json::from_slice(&text).context("Invalid authentication response");
        }
    }

    fn connected(self, response: &Value, key: &auth::Key) -> Result<ClientTransport> {
        if response["version"] != graffitty_protocol::VERSION {
            let server = match &response["version"] {
                Value::Null => "?".to_owned(),
                Value::String(version) => version.clone(),
                version => version.to_string(),
            };
            return Err(IncompatibleProtocol { server, app: graffitty_protocol::VERSION }.into());
        }
        let channel = self
            .channel
            .context("Server did not open the encrypted channel")?;
        tcp(&self.socket)?.set_read_timeout(None)?;
        tcp(&self.socket)?.set_write_timeout(None)?;
        tcp(&self.socket)?.set_nonblocking(true)?;
        let mut peer = NetworkPeer::new(self.socket, channel);
        peer.ready = response.clone();
        if response["video_datagram"].is_object() {
            peer.start_video_datagrams(&response["video_datagram"], key);
        }
        Ok(ClientTransport::Network(Box::new(peer)))
    }
}

pub enum Authentication {
    Connected(ClientTransport),
    CodeRequired(PendingCode),
}

/// A verified password exchange waiting for the user's Telegram second factor.
pub struct PendingCode {
    handshake: Handshake,
    key: auth::Key,
    deadline: Instant,
}

impl PendingCode {
    pub fn submit(mut self, code: &str) -> Result<ClientTransport> {
        ensure!(
            Instant::now() < self.deadline,
            "Telegram code expired; connect again"
        );
        ensure!(
            code.len() == 6 && code.bytes().all(|c| c.is_ascii_digit()),
            "Enter the six-digit Telegram code"
        );
        let proof = self.key.code_proof(code);
        self.handshake
            .send_json(&json!({"type":"auth_code","proof":proof}), self.deadline)?;
        loop {
            let response = self.handshake.read_json(self.deadline)?;
            match response["type"].as_str() {
                Some("ready") => return self.handshake.connected(&response, &self.key),
                Some("error") => return Err(Rejected(server_error(&response).into()).into()),
                _ => bail!("Unexpected response after Telegram verification"),
            }
        }
    }
}

pub fn authenticate(
    url: &str,
    password: &str,
    code: Option<&str>,
) -> Result<Authentication> {
    authenticate_with_capabilities(url, password, code, &serde_json::Map::new())
}

/// Frontends advertise media decoders only after installing a matching decoder
/// path. CLI callers keep the portable default capability set.
pub fn authenticate_with_capabilities(
    url: &str,
    password: &str,
    code: Option<&str>,
    capabilities: &serde_json::Map<String, Value>,
) -> Result<Authentication> {
    let mut context = json!({"type":"auth_start","version":graffitty_protocol::VERSION,"features":["bell"],"chromium_image_format":"png"});
    for key in ["features", "chromium_image_format", "chromium_video", "chromium_stream"] {
        if let Some(value) = capabilities.get(key) { context[key] = value.clone(); }
    }
    let binding = auth::wire::context(&context).map_err(anyhow::Error::msg)?;
    let (client, message) = auth::Client::start(password, &binding).map_err(anyhow::Error::msg)?;
    let mut client = Some(client);
    let mut handshake = Handshake { socket: connect(url)?, channel: None };
    context["message"] = json!(message);
    let deadline = Instant::now() + AUTH_TIMEOUT;
    handshake.send_json(&context, deadline)?;
    let mut key = None;
    loop {
        ensure!(Instant::now() < deadline, "Authentication timed out");
        let response = handshake.read_json(deadline)?;
        match response["type"].as_str() {
            Some("auth_challenge") => {
                let client = client.take().context("Unexpected password challenge")?;
                let (verified, finish) = client
                    .finish(
                        response["message"]
                            .as_str()
                            .context("Missing password challenge")?,
                    )
                    .map_err(Rejected)?;
                handshake.send_json(&json!({"type":"auth_finish","message":finish}), deadline)?;
                // The server answers auth_finish only on the encrypted channel.
                handshake.channel = Some(verified.channel(auth::Role::Client));
                key = Some(verified);
            }
            Some("auth_wait") => {
                if key.is_none() {
                    return Err(unverified());
                }
            }
            Some("auth_code_required") => {
                let key = key.ok_or_else(unverified)?;
                let expires = response["expires_in"].as_u64().unwrap_or(120).min(120);
                let pending = PendingCode {
                    handshake,
                    key,
                    deadline: Instant::now() + Duration::from_secs(expires),
                };
                return match code {
                    Some(code) => Ok(Authentication::Connected(pending.submit(code)?)),
                    None => Ok(Authentication::CodeRequired(pending)),
                };
            }
            Some("ready") => {
                let key = key.ok_or_else(unverified)?;
                return Ok(Authentication::Connected(handshake.connected(&response, &key)?));
            }
            Some("error") => return Err(Rejected(server_error(&response).into()).into()),
            _ => bail!("Unexpected message before authentication"),
        }
    }
}

fn unverified() -> anyhow::Error {
    Rejected("Server did not verify the password".into()).into()
}

fn server_error(response: &Value) -> &str {
    response["message"]
        .as_str()
        .or_else(|| response["error"].as_str())
        .unwrap_or("Authentication rejected")
}

/// Remote Chromium video limits sent as the `chromium_stream` capability;
/// zero means Auto. Auto resolution follows the displayed pane up to 1440p.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct StreamQuality {
    pub max_height: u32,
    pub fps: u32,
    pub bitrate_kbps: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SavedConnection {
    pub name: String,
    /// Exact CLI identity, independent of the display label. Empty selects a
    /// persistent default once the authenticated hostname is known.
    #[serde(default)]
    pub alias: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub initial_session: String,
    #[serde(default)]
    pub hostname: String,
    /// Display metadata learned only after authenticating, absent until then.
    #[serde(default)]
    pub platform: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub remember: bool,
    /// A preference, absent until chosen: Auto.
    #[serde(default)]
    pub chromium_stream: StreamQuality,
}

impl SavedConnection {
    fn validate(&self) -> Result<()> {
        ensure!(self.alias.is_empty() || graffitty_protocol::controller::valid_alias(&self.alias), "Invalid server alias");
        ensure!(
            self.name.len() <= 128 && !self.name.chars().any(char::is_control),
            "Invalid connection name"
        );
        ensure!(self.hostname.len() <= 255 && !self.hostname.chars().any(char::is_control), "Invalid server hostname");
        ensure!(self.platform.len() <= 32 && !self.platform.chars().any(char::is_control), "Invalid server platform");
        ensure!(self.username.len() <= 255 && !self.username.chars().any(char::is_control), "Invalid server username");
        let stream = self.chromium_stream;
        ensure!(
            stream.max_height <= 2160 && stream.fps <= 60 && stream.bitrate_kbps <= 200_000,
            "Invalid Chromium stream quality"
        );
        if let Some(destination) = self.url.strip_prefix("ssh://") {
            validate_ssh_destination(destination)?;
        } else {
            validated_request(&self.url)?;
        }
        validate_ssh_session(&self.initial_session)?;
        Ok(())
    }
}

const MAX_CONNECTION_FILE_BYTES: u64 = 256 * 1024;

pub fn load_connections(path: &Path) -> Result<Vec<SavedConnection>> {
    use io::Read;
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
        Err(error) => return Err(error.into()),
    };
    let mut bytes = Vec::new();
    file.take(MAX_CONNECTION_FILE_BYTES + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= MAX_CONNECTION_FILE_BYTES, "Saved connections file is too large");
    let mut connections: Vec<SavedConnection> =
        serde_json::from_slice(&bytes).context("Invalid saved connections")?;
    ensure!(connections.len() <= 64, "Too many saved connections");
    for connection in &mut connections {
        connection.url = saved_url(&connection.url)?;
        connection.validate()?;
    }
    validate_aliases(&connections)?;
    Ok(connections)
}

pub fn save_connections(path: &Path, connections: &[SavedConnection]) -> Result<()> {
    use io::Write;
    ensure!(connections.len() <= 64, "Too many saved connections");
    for connection in connections {
        connection.validate()?;
    }
    validate_aliases(connections)?;
    let parent = path.parent().context("Missing connections directory")?;
    fs::create_dir_all(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer_pretty(&mut file, connections)?;
    file.write_all(b"\n")?;
    ensure!(file.as_file().metadata()?.len() <= MAX_CONNECTION_FILE_BYTES, "Saved connections file is too large");
    file.as_file().sync_all()?;
    file.persist(path).map_err(|e| e.error)?;
    Ok(())
}

fn connections_lock(path: &Path) -> Result<fs::File> {
    fs::create_dir_all(path.parent().context("Missing connections directory")?)?;
    let lock = fs::OpenOptions::new().create(true).truncate(false).write(true)
        .open(path.with_extension("lock"))?;
    lock.lock()?;
    Ok(lock)
}

/// Persist a selection only while the user still has the machine saved.
pub fn update_saved_session(path: &Path, url: &str, session: &str) -> Result<bool> {
    let url = saved_url(url)?;
    validate_ssh_session(session)?;
    let _lock = connections_lock(path)?;
    let mut entries = load_connections(path)?;
    let Some(entry) = entries.iter_mut().find(|entry| entry.url == url) else { return Ok(false) };
    if entry.initial_session == session { return Ok(false); }
    entry.initial_session = session.to_owned();
    save_connections(path, &entries)?;
    Ok(true)
}

/// A ready message updates only the authenticated fields of a still-saved server.
pub fn update_server_identity(path: &Path, url: &str, hostname: &str, platform: &str, username: &str) -> Result<()> {
    let url = saved_url(url)?;
    let _lock = connections_lock(path)?;
    let mut entries = load_connections(path)?;
    let Some(index) = entries.iter().position(|entry| entry.url == url) else { return Ok(()) };
    let entry = &entries[index];
    if entry.hostname == hostname && entry.platform == platform && entry.username == username {
        return Ok(());
    }
    if entry.alias.is_empty() && !hostname.is_empty() {
        entries[index].alias = hostname_alias(hostname, |alias| entries.iter().any(|other| other.alias == alias));
    }
    let entry = &mut entries[index];
    entry.hostname = hostname.to_owned();
    entry.platform = platform.to_owned();
    entry.username = username.to_owned();
    save_connections(path, &entries)
}

pub fn remove_connection(path: &Path, url: &str) -> Result<bool> {
    let url = saved_url(url)?;
    let _lock = connections_lock(path)?;
    let mut entries = load_connections(path)?;
    let previous = entries.len();
    entries.retain(|entry| entry.url != url);
    if entries.len() == previous { return Ok(false); }
    save_connections(path, &entries)?;
    Ok(true)
}

/// Move a saved server without rewriting credentials or
/// connection identity. The existing array is the single persisted order.
pub fn reorder_connections(path: &Path, source: &str, target: &str, before: bool) -> Result<()> {
    let source = saved_url(source)?;
    let target = saved_url(target)?;
    let _lock = connections_lock(path)?;
    let mut entries = load_connections(path)?;
    ensure!(entries.iter().any(|entry| entry.url == source), "Source server is not saved");
    ensure!(entries.iter().any(|entry| entry.url == target), "Target server is not saved");
    if source == target { return Ok(()); }
    let mut urls: Vec<String> = Vec::new();
    for entry in &entries {
        if entry.url != source && !urls.contains(&entry.url) { urls.push(entry.url.clone()); }
    }
    let index = urls.iter().position(|url| url == &target).expect("validated target");
    urls.insert(index + usize::from(!before), source);
    // Reordering changes only the saved-server order, never its metadata.
    entries.sort_by_key(|entry| urls.iter().position(|url| url == &entry.url).expect("known server"));
    save_connections(path, &entries)
}

/// Update the server identity without ever accepting credentials in
/// the persisted document. Read failures must not overwrite the saved list.
pub fn upsert_connection(path: &Path, connection: SavedConnection) -> Result<SavedConnection> {
    put_connection(path, connection, None)
}

/// Checked under the file lock so a stale editor cannot replace another profile.
pub enum ConnectionWrite<'a> {
    Upsert,
    /// The destination must still be unused.
    Insert,
    /// The saved source must still exist, including when its address is unchanged.
    Edit(&'a str),
}

pub fn put_connection(path: &Path, connection: SavedConnection, previous: Option<&str>) -> Result<SavedConnection> {
    write_connection(path, connection, previous.map_or(ConnectionWrite::Upsert, ConnectionWrite::Edit))
}

pub fn write_connection(path: &Path, mut connection: SavedConnection, mode: ConnectionWrite<'_>) -> Result<SavedConnection> {
    connection.url = saved_url(&connection.url)?;
    connection.validate()?;
    // Several windows can authenticate together. Reserve generated aliases in
    // one read/modify/write transaction, including when the file is new.
    let _lock = connections_lock(path)?;
    let mut connections = load_connections(path)?;
    if matches!(mode, ConnectionWrite::Insert) {
        ensure!(!connections.iter().any(|entry| entry.url == connection.url), "That connection already exists.");
    }
    if let ConnectionWrite::Edit(previous) = mode {
        let old = saved_url(previous)?;
        if old != connection.url {
            ensure!(!connections.iter().any(|entry| entry.url == connection.url), "That connection already exists.");
        }
        let entry = connections.iter_mut().find(|entry| entry.url == old).context("Source server is not saved")?;
        entry.url = connection.url.clone();
    }
    if connection.alias.is_empty() {
        connection.alias = connections.iter()
            .find(|entry| entry.url == connection.url && !entry.alias.is_empty())
            .map(|entry| entry.alias.clone()).unwrap_or_default();
        if connection.alias.is_empty() && !connection.hostname.is_empty() {
            connection.alias = hostname_alias(&connection.hostname, |alias| {
                connections.iter().any(|entry| entry.url != connection.url && entry.alias == alias)
            });
        }
    }
    if let Some(existing) = connections.iter_mut().find(|entry| entry.url == connection.url) {
        // Only signing in learns these (`update_server_identity`). An editor
        // that never had them, or moved the address, must not erase them.
        for (new, known) in [(&mut connection.hostname, &existing.hostname), (&mut connection.platform, &existing.platform),
            (&mut connection.username, &existing.username)] {
            if new.is_empty() { new.clone_from(known); }
        }
        *existing = connection.clone();
    } else {
        connections.push(connection.clone());
    }
    save_connections(path, &connections)?;
    Ok(connection)
}

/// A hostname seeds the address once; later hostname/display-name changes do
/// not rename it. Unsupported characters become separators, never path syntax.
fn hostname_alias(hostname: &str, taken: impl Fn(&str) -> bool) -> String {
    let mut base = String::new();
    for character in hostname.chars() {
        if base.len() == 64 { break; }
        if character.is_ascii_alphanumeric() || "-_.".contains(character) {
            base.push(character.to_ascii_lowercase());
        } else if !base.ends_with('-') {
            base.push('-');
        }
    }
    let base = base.trim_matches(['-', '_', '.']);
    let base = if base.is_empty() { "server" } else { base };
    let mut alias = base.to_owned();
    let mut suffix = 2;
    while taken(&alias) {
        let ending = format!("-{suffix}");
        alias = format!("{}{}", &base[..base.len().min(64 - ending.len())], ending);
        suffix += 1;
    }
    alias
}

fn validate_aliases(connections: &[SavedConnection]) -> Result<()> {
    let mut aliases = std::collections::BTreeMap::new();
    let mut servers = std::collections::BTreeMap::new();
    for entry in connections {
        let url = saved_url(&entry.url)?;
        ensure!(servers.insert(url.clone(), &entry.alias).is_none(), "Server is saved more than once");
        if entry.alias.is_empty() { continue; }
        if let Some(previous) = aliases.insert(&entry.alias, url.clone()) {
            ensure!(previous == url, "Server alias is already assigned to another server");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::{Arc, Mutex, mpsc},
        thread,
    };

    type Server = WebSocket<TcpStream>;

    fn refused_again() -> anyhow::Error {
        anyhow::Error::new(io::Error::from(io::ErrorKind::ConnectionRefused))
    }

    #[test]
    fn a_protocol_mismatch_names_both_versions() {
        let error = anyhow::Error::new(IncompatibleProtocol { server: "7".into(), app: 1 });
        assert_eq!(error.to_string(), "Server protocol 7 is incompatible with app protocol 1. Update Graffitty on both devices.");
        assert!(!interrupted_login(&error) && !rejected_login(&error), "only the user can fix it");
    }

    #[test]
    fn handshake_checks_deadline_for_both_directions() {
        use tungstenite::protocol::Role;
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server, _) = listener.accept().unwrap();
        let mut peer = WebSocket::from_raw_socket(server, Role::Server, None);
        let mut handshake = Handshake {
            socket: WebSocket::from_raw_socket(MaybeTlsStream::Plain(client), Role::Client, None),
            channel: None,
        };
        let expired = Instant::now();
        let future = expired + Duration::from_secs(5);
        let message = json!({"type":"test"});
        assert!(handshake.send_json(&message, expired).is_err());
        handshake.send_json(&message, future).unwrap();
        assert_eq!(peer.read().unwrap().into_text().unwrap(), message.to_string());
        peer.send(Message::Text(message.to_string().into())).unwrap();
        assert!(handshake.read_json(expired).is_err());
        assert_eq!(handshake.read_json(future).unwrap(), message);
    }

    #[test]
    fn recovery_backs_off_and_keeps_authentication_failures_terminal() {
        let delays: Vec<_> = (0..10).map(|n| reconnect_delay(n).as_millis()).collect();
        assert_eq!(delays, [250, 500, 1000, 2000, 4000, 8000, 16000, 30000, 30000, 30000]);
        let refused = anyhow::Error::new(io::Error::from(io::ErrorKind::ConnectionRefused));
        assert!(interrupted_login(&refused.context("redial")));
        let reset = tungstenite::Error::Protocol(tungstenite::error::ProtocolError::HandshakeIncomplete);
        assert!(interrupted_login(&anyhow::Error::new(reset).context("WebSocket handshake failed")));
        assert!(!interrupted_login(&anyhow::Error::msg("Authentication failed")));
        let unresolved = Unresolved(io::Error::other("No address associated with hostname"));
        assert!(interrupted_login(&anyhow::Error::new(unresolved).context("redial")));
        assert!(rejected_login(&unverified().context("sign in")));
        assert!(!rejected_login(&refused_again()));
        let dropped = socket_error(tungstenite::Error::Protocol(
            tungstenite::error::ProtocolError::ResetWithoutClosingHandshake,
        ));
        assert!(interrupted_login(&anyhow::Error::new(dropped).context("poll")));
    }

    #[test]
    fn server_address_defaults_preserve_explicit_endpoints() {
        for (input, expected) in [
            (" desktop.local ", "ws://desktop.local:7183"),
            ("desktop.local:9000", "ws://desktop.local:9000"),
            ("ws://desktop.local", "ws://desktop.local:7183"),
            ("127.0.0.1", "ws://127.0.0.1:7183"),
            ("::1", "ws://[::1]:7183"),
            ("[::1]:9000", "ws://[::1]:9000"),
            ("ws://desktop.local:80/terminal?view=main", "ws://desktop.local:80/terminal?view=main"),
            ("wss://example.test/terminal", "wss://example.test/terminal"),
            ("wss://example.test:9443", "wss://example.test:9443"),
        ] {
            assert_eq!(normalize_server_url(input).unwrap(), expected, "{input}");
            assert!(validated_request(input).is_ok(), "{input}");
        }
        for input in ["", "ws://", "https://example.test", "user:password@example.test", "host:bad", "host:65536", "host:0", "host:", "host\n/path", "host name"] {
            assert!(normalize_server_url(input).is_err(), "{input}");
        }
    }

    fn sealed(channel: &mut auth::Channel, value: Value) -> Message {
        Message::Binary(channel.seal(auth::Kind::Text, value.to_string().as_bytes()).unwrap().into())
    }

    fn opened(channel: &mut auth::Channel, message: Message) -> Result<Value> {
        let (kind, bytes) = channel.open(&message.into_data()).map_err(anyhow::Error::msg)?;
        ensure!(kind == auth::Kind::Text);
        Ok(serde_json::from_slice(&bytes)?)
    }

    /// A one-connection server that runs the real login and then `after` on
    /// the encrypted channel.
    fn serve(
        factor: bool,
        after: impl FnOnce(&mut Server, &mut auth::Channel) -> Result<()> + Send + 'static,
    ) -> (std::net::SocketAddr, mpsc::Receiver<String>, thread::JoinHandle<Result<()>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (tx, rx) = mpsc::channel();
        let worker = thread::spawn(move || -> Result<()> {
            let (tcp, _) = listener.accept()?;
            tcp.set_read_timeout(Some(Duration::from_secs(5)))?;
            let mut socket = tungstenite::accept(tcp)?;
            let start: Value = serde_json::from_str(socket.read()?.to_text()?)?;
            assert_eq!(start["type"], "auth_start");
            assert!(start.get("password").is_none() && start.get("token").is_none());
            let mut server = auth::Server::new(auth::Config::default(), "test-secret-password")
                .map_err(anyhow::Error::msg)?;
            let context = auth::wire::context(&start).map_err(anyhow::Error::msg)?;
            let (pending, message) = server
                .start(start["message"].as_str().unwrap(), &context)
                .map_err(anyhow::Error::msg)?;
            socket.send(Message::Text(
                json!({"type":"auth_challenge","message":message})
                    .to_string()
                    .into(),
            ))?;
            let finish: Value = serde_json::from_str(socket.read()?.to_text()?)?;
            let key = pending
                .finish(finish["message"].as_str().unwrap())
                .map_err(anyhow::Error::msg)?;
            let mut channel = key.channel(auth::Role::Server);
            if factor {
                let mut second = auth::SecondFactor::new(key);
                tx.send(second.code().to_string())?;
                socket.send(sealed(&mut channel, json!({"type":"auth_wait"})))?;
                socket.send(sealed(&mut channel, json!({"type":"auth_code_required","expires_in":120})))?;
                let answer = opened(&mut channel, socket.read()?)?;
                assert_eq!(answer["type"], "auth_code");
                assert!(answer.get("code").is_none());
                if !second.verify(answer["proof"].as_str().unwrap_or("")) {
                    socket.send(sealed(
                        &mut channel,
                        json!({"type":"error","message":"Invalid or expired Telegram code"}),
                    ))?;
                    return Ok(());
                }
            }
            socket.send(sealed(
                &mut channel,
                json!({"type":"ready","version":graffitty_protocol::VERSION,"workspace":"test","epoch":"test","hostname":"Build Host"}),
            ))?;
            after(&mut socket, &mut channel)
        });
        (address, rx, worker)
    }

    fn peer(
        factor: bool,
    ) -> (
        String,
        mpsc::Receiver<String>,
        thread::JoinHandle<Result<()>>,
    ) {
        let (address, rx, worker) = serve(factor, |socket, channel| {
            socket.send(Message::Binary(channel.seal(auth::Kind::Binary, &[1, 2, 3]).unwrap().into()))?;
            Ok(())
        });
        (format!("ws://{address}"), rx, worker)
    }

    fn connect_test(url: &str) -> ClientTransport {
        let Authentication::Connected(connection) =
            authenticate(url, "test-secret-password", None).unwrap()
        else {
            panic!("Unexpected 2FA");
        };
        assert_eq!(connection.remote_ready()["hostname"], "Build Host");
        connection
    }

    /// Copies TCP bytes both ways and keeps what an observer sees in each
    /// direction: client-to-server, then server-to-client.
    fn wiretap(target: std::net::SocketAddr) -> (String, [Arc<Mutex<Vec<u8>>>; 2]) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let captured = [Arc::new(Mutex::new(Vec::new())), Arc::new(Mutex::new(Vec::new()))];
        let logs = captured.clone();
        thread::spawn(move || {
            let (client, _) = listener.accept().unwrap();
            let server = TcpStream::connect(target).unwrap();
            for ((mut from, mut to), log) in [
                (client.try_clone().unwrap(), server.try_clone().unwrap()),
                (server, client),
            ]
            .into_iter()
            .zip(logs)
            {
                thread::spawn(move || {
                    let mut buffer = [0; 4096];
                    while let Ok(n @ 1..) = from.read(&mut buffer) {
                        log.lock().unwrap().extend_from_slice(&buffer[..n]);
                        if to.write_all(&buffer[..n]).is_err() {
                            break;
                        }
                    }
                    let _ = to.shutdown(std::net::Shutdown::Write);
                });
            }
        });
        (url, captured)
    }

    /// WebSocket payloads after the HTTP upgrade, with client masking removed:
    /// masking is not encryption, so the check must look underneath it.
    fn payloads(stream: &[u8]) -> Vec<u8> {
        let mut at = stream.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
        let mut out = Vec::new();
        while at + 2 <= stream.len() {
            let masked = stream[at + 1] & 0x80 != 0;
            let mut length = usize::from(stream[at + 1] & 0x7f);
            at += 2;
            if length == 126 {
                length = usize::from(u16::from_be_bytes([stream[at], stream[at + 1]]));
                at += 2;
            } else if length == 127 {
                length = u64::from_be_bytes(stream[at..at + 8].try_into().unwrap()) as usize;
                at += 8;
            }
            let mask = masked.then(|| {
                at += 4;
                [stream[at - 4], stream[at - 3], stream[at - 2], stream[at - 1]]
            });
            let end = (at + length).min(stream.len());
            out.extend(
                stream[at..end]
                    .iter()
                    .enumerate()
                    .map(|(i, b)| mask.map_or(*b, |m| b ^ m[i % 4])),
            );
            at = end;
        }
        out
    }

    fn receive(connection: &mut ClientTransport) -> Packet {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            match connection.read() {
                Ok(packet) => return packet,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(1))
                }
                Err(error) => panic!("{error}"),
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_backpressured_local_write_keeps_polling() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = dir.path().join("session.sock");
        let listener = ipc::bind(&path).unwrap();
        let stream = ipc::connect(&format!("ipc://{}", path.display())).unwrap();
        let mut receiver = ipc::Peer::new(ipc::accept(&listener).unwrap());
        let mut sender = ClientTransport::Local(ipc::Peer::new(stream));
        sender.send(Packet::Binary(vec![7; ipc::MAX_PACKET])).unwrap();
        assert!(sender.needs_poll(), "buffered local output lost its wakeup");
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            assert!(Instant::now() < deadline);
            if let Err(error) = sender.flush() {
                assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
            }
            match receiver.read() {
                Ok(Packet::Binary(data)) => {
                    assert_eq!(data.len(), ipc::MAX_PACKET);
                    assert!(data.iter().all(|&b| b == 7));
                    break;
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                _ => panic!("unexpected IPC result"),
            }
        }
        assert!(!sender.needs_poll());
    }

    fn expire_probe(connection: &ClientTransport) {
        let ClientTransport::Network(peer) = connection else { unreachable!() };
        *peer.probe_due.lock().unwrap() = Instant::now();
    }

    #[test]
    fn silent_remote_wakes_an_idle_session_and_times_out() {
        let (finish, done) = mpsc::channel();
        let (address, _, server) = serve(false, move |_, _| {
            // TCP remains open but no server traffic gets through.
            done.recv_timeout(Duration::from_secs(5))?;
            Ok(())
        });
        let mut connection = connect_test(&format!("ws://{address}"));
        let wake = connection.readiness().unwrap();
        expire_probe(&connection);
        assert!(wake.is_ready());
        assert_eq!(connection.read().unwrap_err().kind(), io::ErrorKind::WouldBlock);
        assert!(!wake.is_ready());
        expire_probe(&connection);
        assert!(wake.is_ready());
        assert_eq!(connection.read().unwrap_err().kind(), io::ErrorKind::TimedOut);
        finish.send(()).unwrap();
        server.join().unwrap().unwrap();
    }

    #[test]
    fn queued_pong_after_resume_prevents_a_false_disconnect() {
        let (finish, done) = mpsc::channel();
        let (address, _, server) = serve(false, move |socket, _| {
            assert!(matches!(socket.read()?, Message::Ping(_)));
            socket.flush()?;
            done.recv_timeout(Duration::from_secs(5))?;
            Ok(())
        });
        let mut connection = connect_test(&format!("ws://{address}"));
        let wake = connection.readiness().unwrap();
        expire_probe(&connection);
        assert_eq!(connection.read().unwrap_err().kind(), io::ErrorKind::WouldBlock);
        let start = Instant::now();
        while !wake.is_ready() {
            assert!(start.elapsed() < Duration::from_secs(3));
            thread::sleep(Duration::from_millis(2));
        }
        expire_probe(&connection);
        assert_eq!(connection.read().unwrap_err().kind(), io::ErrorKind::WouldBlock);
        assert!(!wake.is_ready());
        finish.send(()).unwrap();
        server.join().unwrap().unwrap();
    }

    #[test]
    fn control_only_read_yields_and_resumes_buffered_work() {
        let (finish, done) = mpsc::channel();
        let (address, _, server) = serve(false, move |socket, channel| {
            for _ in 0..32 { socket.write(Message::Pong(Default::default()))?; }
            socket.write(sealed(channel, json!({"reply":1})))?;
            socket.flush()?;
            done.recv_timeout(Duration::from_secs(3))?;
            Ok(())
        });
        let mut connection = connect_test(&format!("ws://{address}"));
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            match connection.read() {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock && connection.needs_poll() => break,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline => thread::yield_now(),
                _ => panic!("control frames did not yield before the application reply"),
            }
        }
        assert!(matches!(receive(&mut connection), Packet::Text(bytes) if serde_json::from_slice::<Value>(&bytes).unwrap()["reply"] == 1));
        assert!(!connection.needs_poll());
        finish.send(()).unwrap();
        server.join().unwrap().unwrap();
    }

    #[test]
    fn queued_video_and_reliable_replies_each_get_a_turn() {
        let (start, wait) = mpsc::channel();
        let (finish, done) = mpsc::channel();
        let (address, _, server) = serve(false, move |socket, channel| {
            wait.recv_timeout(Duration::from_secs(3))?;
            for n in 1..=2 { socket.write(sealed(channel, json!({"reply":n})))?; }
            socket.flush()?;
            done.recv_timeout(Duration::from_secs(3))?;
            Ok(())
        });
        let mut connection = connect_test(&format!("ws://{address}"));
        let ClientTransport::Network(peer) = &mut connection else { unreachable!() };
        let packets = (1..=3).map(|n| graffitty_protocol::pack(&json!({"type":"chromium","frame":n}), &[n]).unwrap()).collect();
        peer.video_datagrams = Some(crate::video_datagram::VideoDatagramLink::with_messages(packets));
        start.send(()).unwrap();
        let stream = tcp(&peer.socket).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while let Err(error) = stream.peek(&mut [0]) {
            assert!(error.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline);
            thread::yield_now();
        }
        for n in 1..=2 {
            let Packet::Binary(bytes) = receive(&mut connection) else { panic!("expected video") };
            assert_eq!(graffitty_protocol::unpack(&bytes, ipc::MAX_PACKET).unwrap().1, &[n]);
            let Packet::Text(bytes) = receive(&mut connection) else { panic!("video delayed a ready WebSocket reply") };
            assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap()["reply"], n);
        }
        assert!(matches!(receive(&mut connection), Packet::Binary(_)));
        finish.send(()).unwrap();
        server.join().unwrap().unwrap();
    }

    #[test]
    fn abandoned_static_video_returns_credit_and_requests_recovery_without_another_frame() {
        let (address, _, server) = serve(false, |socket, channel| {
            for (session, frame) in [(12, 9), (18, 3)] {
                assert_eq!(opened(channel, socket.read()?)?, json!({"type":"chromium_ack", "session":session, "frame":frame}));
                assert_eq!(opened(channel, socket.read()?)?, json!({"type":"chromium_video_reset", "session":session}));
            }
            Ok(())
        });
        let mut connection = connect_test(&format!("ws://{address}"));
        let ClientTransport::Network(peer) = &mut connection else { unreachable!() };
        peer.video_datagrams = Some(crate::video_datagram::VideoDatagramLink::with_abandoned(vec![(12, 9), (18, 3), (12, 4)]));
        assert!(matches!(receive(&mut connection), Packet::Text(bytes) if bytes == br#"{"type":"video_transport_changed"}"#));
        connection.flush().unwrap();
        server.join().unwrap().unwrap();
    }

    #[test]
    fn queued_video_reset_flushes_when_the_reader_resumes() {
        // The ephemeral loopback server reads nothing until `resume`, so the
        // socket stays full for as long as the test needs.
        let (resume, wait) = mpsc::channel();
        let (address, _, server) = serve(false, move |socket, channel| {
            let count = wait.recv_timeout(Duration::from_secs(5))?;
            for index in 0..count {
                let Message::Binary(record) = socket.read()? else { anyhow::bail!("missing pending data") };
                let (_, data) = channel.open(&record).map_err(anyhow::Error::msg)?;
                assert_eq!((data.len(), data[0]), (1024 * 1024, index));
            }
            // The recovery request follows the data queued before it, in order.
            assert_eq!(opened(channel, socket.read()?)?, json!({"type":"chromium_ack","session":12,"frame":9}));
            assert_eq!(opened(channel, socket.read()?)?, json!({"type":"chromium_video_reset","session":12}));
            Ok(())
        });
        let mut connection = connect_test(&format!("ws://{address}"));
        let mut count = 0u8;
        // A first partial write can drain into the peer's kernel buffer
        // before the reset is queued. Confirm sustained pressure first.
        let mut blocked = 0;
        while blocked < 3 {
            if !connection.needs_flush() {
                assert!(count < 32, "loopback socket did not apply backpressure");
                connection.send(Packet::Binary(vec![count; 1024 * 1024])).unwrap();
                count += 1;
            }
            thread::sleep(Duration::from_millis(10));
            match connection.flush() {
                Ok(()) => blocked = 0,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => blocked += 1,
                Err(e) => panic!("filling loopback socket: {e}"),
            }
        }
        let ClientTransport::Network(peer) = &mut connection else { unreachable!() };
        peer.video_datagrams = Some(crate::video_datagram::VideoDatagramLink::with_abandoned(vec![(12, 9)]));
        assert!(matches!(peer.read_datagram().unwrap(), Some(Packet::Text(_))));
        // Denied while the reader is stalled: the reset stays queued, not dropped or failed.
        for _ in 0..3 {
            assert_eq!(connection.flush().unwrap_err().kind(), io::ErrorKind::WouldBlock);
            assert!(connection.needs_flush() && connection.needs_poll());
        }
        resume.send(count).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while connection.needs_flush() {
            if let Err(error) = connection.flush() { assert_eq!(error.kind(), io::ErrorKind::WouldBlock); }
            assert!(Instant::now() < deadline, "the queued reset never flushed");
            thread::yield_now();
        }
        server.join().unwrap().unwrap();
    }

    #[test]
    fn opaque_loopback_connection_uses_the_packet_transport() {
        let (url, _, worker) = peer(false);
        let Authentication::Connected(mut connection) =
            authenticate(&url, "test-secret-password", None).unwrap()
        else {
            panic!("Unexpected 2FA");
        };
        assert!(matches!(receive(&mut connection),Packet::Binary(bytes) if bytes==[1,2,3]));
        worker.join().unwrap().unwrap();
    }

    #[test]
    fn telegram_proof_uses_existing_challenge_without_delivery() {
        let (url, code, worker) = peer(true);
        let Authentication::CodeRequired(pending) =
            authenticate(&url, "test-secret-password", None).unwrap()
        else {
            panic!("2FA was bypassed");
        };
        let mut connection = pending.submit(&code.recv().unwrap()).unwrap();
        assert!(matches!(receive(&mut connection), Packet::Binary(_)));
        worker.join().unwrap().unwrap();
    }

    #[test]
    fn incorrect_password_and_code_preserve_failure() {
        let (url, _, worker) = peer(false);
        assert!(authenticate(&url, "wrong-password", None).is_err());
        assert!(worker.join().unwrap().is_err());
        let (url, code, worker) = peer(true);
        let Authentication::CodeRequired(pending) =
            authenticate(&url, "test-secret-password", None).unwrap()
        else {
            panic!("2FA was bypassed");
        };
        let actual = code.recv().unwrap();
        let wrong = if actual == "000000" {
            "111111"
        } else {
            "000000"
        };
        assert_eq!(
            pending.submit(wrong).err().unwrap().to_string(),
            "Invalid or expired Telegram code"
        );
        worker.join().unwrap().unwrap();
    }

    #[test]
    fn an_observer_sees_no_session_content() {
        let (from_client, received) = mpsc::channel();
        let (address, _, worker) = serve(false, move |socket, channel| {
            socket.send(Message::Binary(
                channel.seal(auth::Kind::Binary, b"server-secret-output").unwrap().into(),
            ))?;
            let (_, bytes) = channel
                .open(&socket.read()?.into_data())
                .map_err(anyhow::Error::msg)?;
            from_client.send(bytes)?;
            Ok(())
        });
        let (url, captured) = wiretap(address);
        let mut connection = connect_test(&url);
        assert!(matches!(receive(&mut connection), Packet::Binary(bytes) if bytes == b"server-secret-output"));
        connection
            .send(Packet::Binary(b"client-secret-keystrokes".to_vec()))
            .unwrap();
        connection.flush().unwrap();
        assert_eq!(
            received.recv_timeout(Duration::from_secs(5)).unwrap(),
            b"client-secret-keystrokes"
        );
        worker.join().unwrap().unwrap();
        let sent = payloads(&captured[0].lock().unwrap());
        let received = payloads(&captured[1].lock().unwrap());
        let seen = |stream: &[u8], needle: &[u8]| stream.windows(needle.len()).any(|w| w == needle);
        assert!(seen(&sent, b"auth_start"), "The wiretap reads the login request");
        assert!(seen(&received, b"auth_challenge"), "The wiretap reads the challenge");
        for secret in [&b"client-secret-keystrokes"[..], b"test-secret-password"] {
            assert!(!seen(&sent, secret), "{} leaked", String::from_utf8_lossy(secret));
        }
        for secret in [&b"server-secret-output"[..], b"ready"] {
            assert!(!seen(&received, secret), "{} leaked", String::from_utf8_lossy(secret));
        }
    }

    #[test]
    fn injected_and_replayed_records_end_the_connection() {
        type Attack = fn(&mut Server, &mut auth::Channel) -> Result<()>;
        let attacks: [Attack; 3] = [
            |socket, _| {
                socket.send(Message::Text(r#"{"type":"topology","panes":[]}"#.into()))?;
                Ok(())
            },
            |socket, _| {
                socket.send(Message::Binary(vec![7; 300].into()))?;
                Ok(())
            },
            |socket, channel| {
                let record = channel.seal(auth::Kind::Binary, &[1]).map_err(anyhow::Error::msg)?;
                socket.send(Message::Binary(record.clone().into()))?;
                socket.send(Message::Binary(record.into()))?;
                Ok(())
            },
        ];
        for (index, attack) in attacks.into_iter().enumerate() {
            let (address, _, worker) = serve(false, attack);
            let mut connection = connect_test(&format!("ws://{address}"));
            if index == 2 {
                assert!(matches!(receive(&mut connection), Packet::Binary(bytes) if bytes == [1]));
            }
            let deadline = Instant::now() + Duration::from_secs(3);
            let error = loop {
                match connection.read() {
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                        thread::sleep(Duration::from_millis(1))
                    }
                    Err(e) => break e,
                    Ok(_) => panic!("attack {index}: accepted a forged packet"),
                }
            };
            assert_eq!(error.kind(), io::ErrorKind::InvalidData, "attack {index}: {error}");
            assert!(connection.send(Packet::Text(b"{}".to_vec())).is_err(), "attack {index} left the channel open");
            worker.join().unwrap().unwrap();
        }
    }

    #[test]
    fn saved_url_limit_includes_the_default_scheme_and_port() {
        let prefix = "server.test/";
        let suffix = "x".repeat(4096 - "ws://server.test:7183/".len());
        let address = format!("{prefix}{suffix}");
        let normalized = normalize_server_url(&address).unwrap();
        assert_eq!(normalized.len(), 4096);
        assert_eq!(normalize_server_url(&normalized).unwrap(), normalized);
        assert!(normalize_server_url(&format!("{address}x")).is_err());
    }

    #[test]
    fn oversized_connection_list_preserves_the_previous_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("connections.json");
        let profiles: Vec<SavedConnection> = (0..64).map(|i| {
            serde_json::from_value(json!({
                "name": format!("Server {i}"),
                "url": format!("wss://server-{i}.test/{}", "a".repeat(4000))
            })).unwrap()
        }).collect();
        save_connections(&path, &profiles[..1]).unwrap();
        let error = save_connections(&path, &profiles).unwrap_err();
        assert_eq!(error.to_string(), "Saved connections file is too large");
        assert_eq!(load_connections(&path).unwrap(), profiles[..1]);
    }

    #[test]
    fn saved_connections_contain_only_reconnect_metadata() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("connections.json");
        let saved = vec![SavedConnection {
            name: "Home".into(),
            alias: "home".into(),
            url: "wss://example.test/graffitty".into(),
            initial_session: String::new(),
            hostname: "build".into(),
            platform: "linux".into(),
            username: "developer".into(),
            remember: false,
            chromium_stream: StreamQuality { max_height: 2160, fps: 30, bitrate_kbps: 0 },
        }];
        save_connections(&path, &saved).unwrap();
        assert_eq!(load_connections(&path).unwrap(), saved);
        let value: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(value[0].as_object().unwrap().len(), 8);
        // A connection saved before choosing stream limits streams with Auto.
        fs::write(&path, br#"[{"name":"Home","url":"wss://example.test/graffitty"}]"#).unwrap();
        assert_eq!(load_connections(&path).unwrap()[0].chromium_stream, StreamQuality::default());
        fs::write(&path, br#"[{"name":"Home","url":"wss://example.test/graffitty","chromium_stream":{"max_height":4320,"fps":0,"bitrate_kbps":0}}]"#).unwrap();
        assert!(load_connections(&path).is_err());
        assert!(validated_request("ws://user:password@example.test").is_err());
        assert!(validated_request("https://example.test").is_err());
    }

    #[test]
    fn aliases_are_server_scoped_and_independent_of_labels() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("connections.json");
        let entry = |url: &str, alias: &str| serde_json::from_value::<SavedConnection>(json!({
            "name":"Same display label", "alias":alias, "url":url
        })).unwrap();
        let a = entry("wss://a.test", "build");
        save_connections(&path, &[a.clone()]).unwrap();
        let before = fs::read(&path).unwrap();
        assert!(upsert_connection(&path, entry("wss://b.test", "build")).is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
        let mut renamed = a;
        renamed.alias = "worker".into();
        upsert_connection(&path, renamed).unwrap();
        assert!(load_connections(&path).unwrap().iter().all(|c| c.alias == "worker"));
        for invalid in ["../build", "host:7183", "a b", "/build"] {
            assert!(upsert_connection(&path, entry("wss://b.test", invalid)).is_err());
        }
    }

    #[test]
    fn hostname_defaults_are_unique_persistent_and_overridable() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("connections.json");
        let entry = |url: &str, hostname: &str| serde_json::from_value::<SavedConnection>(json!({
            "name":"Display label", "url":url, "hostname":hostname
        })).unwrap();
        // An unverified endpoint has no hostname to choose from yet.
        assert!(upsert_connection(&path, entry("wss://a.test", "")).unwrap().alias.is_empty());
        let mut first = upsert_connection(&path, entry("wss://a.test", "Build Host")).unwrap();
        assert_eq!(first.alias, "build-host");
        assert_eq!(upsert_connection(&path, entry("wss://b.test", "Build Host")).unwrap().alias, "build-host-2");
        let renamed_host = entry("wss://a.test", "New Hostname");
        assert_eq!(upsert_connection(&path, renamed_host).unwrap().alias, "build-host");
        first.alias = "custom".into();
        upsert_connection(&path, first).unwrap();
        assert_eq!(upsert_connection(&path, entry("wss://a.test", "New Hostname")).unwrap().alias, "custom");
        assert!(load_connections(&path).unwrap().iter().filter(|e| e.url == "wss://a.test").all(|e| e.alias == "custom"));
        let mut entries = load_connections(&path).unwrap();
        let mut bare = entry("ws://c.test", "Build Host");
        bare.alias = "reserved".into();
        entries.push(bare);
        save_connections(&path, &entries).unwrap();
        assert_eq!(upsert_connection(&path, entry("ws://c.test:7183", "Build Host")).unwrap().alias, "reserved");
    }

    #[test]
    fn hostname_defaults_are_valid_even_for_non_hostname_display_metadata() {
        for (hostname, expected) in [("Build.Example", "build.example"), ("../Build Host!", "build-host"), ("개발🙂", "server")] {
            let alias = hostname_alias(hostname, |_| false);
            assert_eq!(alias, expected);
            assert!(graffitty_protocol::controller::valid_alias(&alias));
        }
        let hostname = "a".repeat(255);
        let first = hostname_alias(&hostname, |_| false);
        let second = hostname_alias(&hostname, |alias| alias == first);
        assert_eq!(first.len(), 64);
        assert_eq!(second.len(), 64);
        assert!(second.ends_with("-2"));
    }

    #[test]
    fn concurrent_logins_reserve_different_hostname_aliases() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("connections.json");
        let barrier = std::sync::Barrier::new(4);
        thread::scope(|scope| {
            let jobs: Vec<_> = (0..4).map(|index| {
                let path = &path;
                let barrier = &barrier;
                scope.spawn(move || {
                    let entry = serde_json::from_value(json!({"name":"", "url":format!("wss://fixture-{index}.test"),
                        "hostname":"Build"})).unwrap();
                    barrier.wait();
                    upsert_connection(path, entry).unwrap().alias
                })
            }).collect();
            let aliases: std::collections::BTreeSet<_> = jobs.into_iter().map(|job| job.join().unwrap()).collect();
            assert_eq!(aliases, ["build", "build-2", "build-3", "build-4"].map(String::from).into());
        });
        assert_eq!(load_connections(&path).unwrap().len(), 4);
    }

    #[test]
    fn saved_server_mutations_recognize_legacy_addresses_without_ports() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("connections.json");
        let legacy = br#"[{"name":"A","alias":"alpha","url":"ws://a.test"},{"name":"B","alias":"beta","url":"ws://b.test"}]"#;
        let a = "ws://a.test:7183";
        let b = "ws://b.test:7183";

        fs::write(&path, legacy).unwrap();
        assert!(update_saved_session(&path, a, "$2").unwrap());
        let entries = load_connections(&path).unwrap();
        assert_eq!(entries[0].url, a);
        assert_eq!(entries[0].initial_session, "$2");
        assert!(entries[1].initial_session.is_empty());

        fs::write(&path, legacy).unwrap();
        reorder_connections(&path, b, a, true).unwrap();
        let entries = load_connections(&path).unwrap();
        assert_eq!((entries[0].alias.as_str(), entries[1].alias.as_str()), ("beta", "alpha"));

        fs::write(&path, legacy).unwrap();
        assert!(remove_connection(&path, a).unwrap());
        let entries = load_connections(&path).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].url, b);
    }

    #[test]
    fn saved_connection_reordering_preserves_groups_and_metadata() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("connections.json");
        let entries: Vec<SavedConnection> = ["a", "b", "c"]
            .into_iter().map(|server| serde_json::from_value(json!({
                "name": server, "url": format!("wss://{server}.test"),
                "hostname": "host", "username": "developer", "remember": true,
                "chromium_stream": {"max_height": 1080, "fps": 30, "bitrate_kbps": 4000}
            })).unwrap()).collect();
        save_connections(&path, &entries).unwrap();
        reorder_connections(&path, "wss://a.test", "wss://c.test", false).unwrap();
        assert_eq!(load_connections(&path).unwrap(), vec![entries[1].clone(), entries[2].clone(), entries[0].clone()]);
        reorder_connections(&path, "wss://a.test", "wss://b.test", true).unwrap();
        assert_eq!(load_connections(&path).unwrap(), entries);
        let bytes = fs::read(&path).unwrap();
        reorder_connections(&path, "wss://a.test", "wss://a.test", true).unwrap();
        assert!(reorder_connections(&path, "wss://missing.test", "wss://a.test", true).is_err());
        assert_eq!(fs::read(&path).unwrap(), bytes);
        fs::write(&path, b"broken JSON").unwrap();
        assert!(reorder_connections(&path, "wss://a.test", "wss://b.test", true).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"broken JSON");
    }

    #[test]
    fn ssh_profiles_keep_the_machine_identity_across_session_changes_and_reordering() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("connections.json");
        let direct: SavedConnection = serde_json::from_value(json!({"name":"Direct","url":"ws://example.test:7183"})).unwrap();
        let mut ssh: SavedConnection = serde_json::from_value(json!({"name":"SSH","url":"ssh://dev@Build-Alias"})).unwrap();
        assert!(ssh.initial_session.is_empty());
        save_connections(&path, &[direct.clone(), ssh.clone()]).unwrap();
        ssh.initial_session = "$2".into();
        upsert_connection(&path, ssh.clone()).unwrap();
        reorder_connections(&path, &ssh.url, &direct.url, true).unwrap();
        assert_eq!(load_connections(&path).unwrap(), vec![ssh.clone(), direct]);
        let before = fs::read(&path).unwrap();
        for session in ["a b", "name/new", "$", "$0", "$02", "$+2", "$18446744073709551616", &"x".repeat(65)] {
            ssh.initial_session = session.into();
            assert!(upsert_connection(&path, ssh.clone()).is_err());
        }
        ssh.initial_session.clear();
        for host in ["", "-oProxyCommand=example", "foo bar", "user@host/path", "host?query",
                     "user:password@host", "host:22", "@host", "u@v@host", "host\n", "[::1", "fe80::1%"] {
            ssh.url = format!("ssh://{host}");
            assert!(upsert_connection(&path, ssh.clone()).is_err(), "{host:?}");
        }
        assert_eq!(fs::read(&path).unwrap(), before);
        for host in ["Build-Alias", "dev@127.0.0.1", "dev@[::1]", "fe80::1%en0"] {
            assert_eq!(saved_url(&format!("ssh://{host}")).unwrap(), format!("ssh://{host}"));
        }
        assert!(validated_request("ssh://Build-Alias").is_err());
    }

    #[test]
    fn updating_last_session_never_recreates_a_forgotten_profile() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("connections.json");
        let url = "ssh://desk";
        assert!(!update_saved_session(&path, url, "$2").unwrap());
        assert!(!path.exists());
        let entry = serde_json::from_value(json!({"name":"Desk", "url":url})).unwrap();
        upsert_connection(&path, entry).unwrap();
        assert!(update_saved_session(&path, url, "$2").unwrap());
        assert!(!update_saved_session(&path, url, "$2").unwrap());
        assert_eq!(load_connections(&path).unwrap()[0].initial_session, "$2");
        std::thread::scope(|scope| {
            scope.spawn(|| remove_connection(&path, url).unwrap());
            scope.spawn(|| update_saved_session(&path, url, "$3").unwrap());
        });
        assert!(!update_saved_session(&path, url, "$4").unwrap());
        assert!(load_connections(&path).unwrap().is_empty());
    }

    #[test]
    fn saved_connections_reject_session_selection() {
        assert!(serde_json::from_value::<SavedConnection>(json!({
            "name":"Build", "url":"wss://example.test", "workspace":"$0"
        })).is_err());
    }

    #[test]
    fn editing_profile_address_preserves_alias_and_order_and_rejects_collisions() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("connections.json");
        let first: SavedConnection = serde_json::from_value(json!({
            "name": "First", "url": "ssh://one", "alias": "one"
        })).unwrap();
        let second: SavedConnection = serde_json::from_value(json!({
            "name": "Second", "url": "ssh://two"
        })).unwrap();
        save_connections(&path, &[first.clone(), second.clone()]).unwrap();
        let mut edited = first.clone();
        edited.alias.clear();
        edited.url = second.url.clone();
        let bytes = fs::read(&path).unwrap();
        assert!(put_connection(&path, edited.clone(), Some(&first.url)).is_err());
        assert_eq!(fs::read(&path).unwrap(), bytes);
        edited.url = "ssh://three".into();
        let saved = put_connection(&path, edited, Some(&first.url)).unwrap();
        assert_eq!(saved.alias, first.alias);
        assert_eq!(load_connections(&path).unwrap(), vec![saved, second]);
    }

    #[test]
    fn ready_metadata_preserves_edits_and_respects_removal() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("connections.json");
        let url = "ws://desk.test";
        let entry = serde_json::from_value(json!({"url": url, "name": "Desk", "remember": true})).unwrap();
        let mut edited = upsert_connection(&path, entry).unwrap();
        edited.name = "Edited during login".into();
        edited.initial_session = "$2".into();
        put_connection(&path, edited.clone(), Some(url)).unwrap();
        update_server_identity(&path, url, "Workstation", "linux", "dev").unwrap();
        edited.hostname = "Workstation".into();
        edited.alias = "workstation".into();
        edited.platform = "linux".into();
        edited.username = "dev".into();
        assert_eq!(load_connections(&path).unwrap(), vec![edited]);
        remove_connection(&path, url).unwrap();
        update_server_identity(&path, url, "New name", "linux", "dev").unwrap();
        assert!(load_connections(&path).unwrap().is_empty());
    }

    #[test]
    fn editing_a_forgotten_profile_does_not_recreate_it() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("connections.json");
        let profile = serde_json::from_value(json!({"url": "ws://desk.test", "name": "Desk"})).unwrap();
        let mut edited = upsert_connection(&path, profile).unwrap();
        let old = edited.url.clone();
        assert!(write_connection(&path, edited.clone(), ConnectionWrite::Insert).is_err());
        remove_connection(&path, &old).unwrap();
        edited.name = "New label".into();
        assert!(put_connection(&path, edited, Some(&old)).is_err());
        assert!(load_connections(&path).unwrap().is_empty());
    }

    #[test]
    fn saved_connection_updates_validate_without_overwriting_corrupt_state() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("connections.json");
        let mut saved: SavedConnection = serde_json::from_value(json!({
            "name": "Build", "url": "wss://example.test",
            "hostname": "build", "remember": false, "chromium_stream": {}
        })).unwrap();
        saved = upsert_connection(&path, saved).unwrap();
        saved.name = "Build renamed".into();
        upsert_connection(&path, saved.clone()).unwrap();
        assert_eq!(load_connections(&path).unwrap(), vec![saved.clone()]);
        saved.name = "invalid\nname".into();
        assert!(upsert_connection(&path, saved.clone()).is_err());
        assert_eq!(load_connections(&path).unwrap()[0].name, "Build renamed");
        saved.name = "Build renamed".into();
        for (field, invalid) in [("username", "bad\nname"), ("platform", "bad\nplatform")] {
            let mut metadata = serde_json::to_value(&saved).unwrap();
            metadata[field] = json!(invalid);
            assert!(upsert_connection(&path, serde_json::from_value(metadata).unwrap()).is_err());
        }
        let mut with_password = serde_json::to_value(&saved).unwrap();
        with_password["token"] = json!("must never be persisted");
        assert!(serde_json::from_value::<SavedConnection>(with_password).is_err());
        fs::write(&path, b"broken JSON").unwrap();
        assert!(upsert_connection(&path, saved).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"broken JSON");
    }

    #[test]
    fn remember_false_invalid_url_and_edit_recovery_keep_single_tokenless_entry() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("connections.json");
        let entry: SavedConnection = serde_json::from_value(json!({
            "name": "Build server",
            "url": "ws://remote.test:7183",
            "remember": false
        }))
        .unwrap();
        let saved = write_connection(&path, entry, ConnectionWrite::Upsert).unwrap();
        let raw = fs::read_to_string(&path).unwrap();
        let parsed: Value = serde_json::from_str(&raw).unwrap();
        let rows = parsed.as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["name"], "Build server");
        assert_eq!(rows[0]["remember"], false);
        assert!(rows[0].get("token").is_none(), "plaintext password must not persist");

        // Invalid https:// URL is rejected without altering saved entries.
        let before = fs::read(&path).unwrap();
        let invalid: SavedConnection = serde_json::from_value(json!({
            "name": "Bad",
            "url": "https://example.invalid",
            "remember": false
        }))
        .unwrap();
        assert!(write_connection(&path, invalid, ConnectionWrite::Upsert).is_err());
        assert_eq!(fs::read(&path).unwrap(), before);

        // Editing the existing entry during auth recovery never creates a duplicate.
        let recovered = write_connection(&path, saved.clone(), ConnectionWrite::Edit(&saved.url)).unwrap();
        assert_eq!(load_connections(&path).unwrap(), vec![recovered]);

        // Typed authentication rejections stay classified as rejected (never retried as interrupted).
        let rejected = anyhow::Error::new(Rejected("Authentication failed".into())).context("sign in");
        assert!(rejected_login(&rejected) && !interrupted_login(&rejected));
    }

    #[test]
    fn video_datagram_offer_confirms_delivers_chromium_frames_and_falls_back_to_websocket() {
        use graffitty_video_datagram as wire;
        use std::net::UdpSocket;

        // Without a server offer, `video_transport` reports WebSocket with reason "unoffered".
        let (unoffered_addr, _, unoffered_worker) = serve(false, |_, _| Ok(()));
        let unoffered = connect_test(&format!("ws://{unoffered_addr}"));
        let status = unoffered
            .video_transport(true)
            .expect("network transport reports video_transport status");
        assert_eq!(status["streaming"], true);
        assert_eq!(status["transport"], "websocket");
        assert_eq!(status["reason"], "unoffered");
        assert!(status.get("address").is_none());
        unoffered_worker.join().unwrap().unwrap();

        // With an offered UDP endpoint, encrypted login probes UDP, promotes to "datagram",
        // ignores non-chromium packets, delivers chromium frames, and falls back to WebSocket
        // with reason "stopped" once hello replies cease.
        let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
        udp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let udp_port = udp.local_addr().unwrap().port();
        let ssrc = 0x51a7_c0de_u32;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let ws_addr = listener.local_addr().unwrap();
        let (reply_hello_tx, reply_hello_rx) = mpsc::channel();
        let (send_ws_tx, send_ws_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();

        let worker = thread::spawn(move || -> Result<()> {
            let (tcp, _) = listener.accept()?;
            tcp.set_read_timeout(Some(Duration::from_secs(5)))?;
            let mut socket = tungstenite::accept(tcp)?;
            let start: Value = serde_json::from_str(socket.read()?.to_text()?)?;
            let mut server = auth::Server::new(auth::Config::default(), "test-secret-password")
                .map_err(anyhow::Error::msg)?;
            let context = auth::wire::context(&start).map_err(anyhow::Error::msg)?;
            let (pending, message) = server
                .start(start["message"].as_str().unwrap(), &context)
                .map_err(anyhow::Error::msg)?;
            socket.send(Message::Text(
                json!({"type": "auth_challenge", "message": message})
                    .to_string()
                    .into(),
            ))?;
            let finish: Value = serde_json::from_str(socket.read()?.to_text()?)?;
            let key = pending
                .finish(finish["message"].as_str().unwrap())
                .map_err(anyhow::Error::msg)?;
            let mut channel = key.channel(auth::Role::Server);
            let mut sender = wire::Sender::new(key.datagram(auth::Role::Server), ssrc);
            socket.send(sealed(
                &mut channel,
                json!({
                    "type": "ready",
                    "version": graffitty_protocol::VERSION,
                    "workspace": "test",
                    "epoch": "test",
                    "hostname": "Build Host",
                    "video_datagram": {"port": udp_port, "ssrc": ssrc},
                }),
            ))?;

            reply_hello_rx.recv_timeout(Duration::from_secs(5))?;
            let mut buf = [0u8; 2048];
            let (len, peer) = udp.recv_from(&mut buf)?;
            let feedback = sender.open(&buf[..len]).map_err(anyhow::Error::msg)?;
            let reply = sender
                .reply(&feedback.hello.context("expected UDP hello")?)
                .map_err(anyhow::Error::msg)?;
            udp.send_to(&reply, peer)?;

            // Send a non-chromium packet first (must be rejected by `read_datagram`)
            // followed by a real chromium frame over UDP.
            let now = Instant::now();
            let bogus = graffitty_protocol::pack(
                &json!({"type": "terminal", "session": 42}),
                b"non-chromium-ignored",
            )?;
            let video = graffitty_protocol::pack(
                &json!({"type": "chromium", "session": 42, "frame": 2, "key": true}),
                b"udp-chromium-frame",
            )?;
            sender.send(42, 1, bogus, now).map_err(anyhow::Error::msg)?;
            sender.send(42, 2, video, now).map_err(anyhow::Error::msg)?;
            sender.set_rate(1e12);
            sender.poll(now + Duration::from_secs(1), |pkt| {
                udp.send_to(pkt, peer).map(|_| ())
            })?;

            // Stop answering hellos so the client drops out of datagram mode, then
            // resume delivery over the encrypted WebSocket.
            send_ws_rx.recv_timeout(Duration::from_secs(10))?;
            let fallback = graffitty_protocol::pack(
                &json!({"type": "chromium", "session": 42, "frame": 3, "key": true}),
                b"ws-fallback-frame",
            )?;
            socket.send(Message::Binary(
                channel
                    .seal(auth::Kind::Binary, &fallback)
                    .map_err(anyhow::Error::msg)?
                    .into(),
            ))?;
            done_rx.recv_timeout(Duration::from_secs(5))?;
            Ok(())
        });

        let mut connection = connect_test(&format!("ws://{ws_addr}"));
        let pending = connection.video_transport(true).unwrap();
        assert_eq!(pending["transport"], "websocket");
        assert_eq!(pending["reason"], "no_reply");
        assert_eq!(pending["address"], format!("127.0.0.1:{udp_port}"));

        reply_hello_tx.send(()).unwrap();
        assert!(matches!(
            receive(&mut connection),
            Packet::Text(bytes) if bytes == br#"{"type":"video_transport_changed"}"#
        ));
        let active = connection.video_transport(true).unwrap();
        assert_eq!(active["transport"], "datagram");
        assert!(active.get("reason").is_none(), "{active}");
        assert!(active["round_trip_ms"].as_f64().unwrap() >= 0.0, "{active}");

        // Non-chromium UDP message is dropped; the next delivered packet is frame 2.
        let Packet::Binary(bytes) = receive(&mut connection) else {
            panic!("expected UDP chromium frame");
        };
        let (header, payload) = graffitty_protocol::unpack(&bytes, ipc::MAX_PACKET).unwrap();
        assert_eq!(header["type"], "chromium");
        assert_eq!(header["session"], 42);
        assert_eq!(header["frame"], 2);
        assert_eq!(header["key"], true);
        assert_eq!(payload, b"udp-chromium-frame");
        assert!(connection.video_transport(true).unwrap()["frames"].as_u64().unwrap() >= 1);

        // Without further hello replies, SILENT (3 s) transitions back to WebSocket ("stopped").
        let deadline = Instant::now() + Duration::from_secs(6);
        loop {
            match connection.read() {
                Ok(Packet::Text(bytes)) if bytes == br#"{"type":"video_transport_changed"}"# => break,
                Ok(other) => panic!("unexpected packet while awaiting datagram silence: {other:?}"),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(20));
                }
                Err(e) => panic!("datagram silence did not trigger fallback: {e}"),
            }
        }
        let fallen_back = connection.video_transport(true).unwrap();
        assert_eq!(fallen_back["transport"], "websocket");
        assert_eq!(fallen_back["reason"], "stopped");

        // Subsequent chromium frames arrive over the encrypted WebSocket.
        send_ws_tx.send(()).unwrap();
        let Packet::Binary(ws_bytes) = receive(&mut connection) else {
            panic!("expected WebSocket fallback chromium frame");
        };
        let (ws_header, ws_payload) = graffitty_protocol::unpack(&ws_bytes, ipc::MAX_PACKET).unwrap();
        assert_eq!(ws_header["type"], "chromium");
        assert_eq!(ws_header["frame"], 3);
        assert_eq!(ws_payload, b"ws-fallback-frame");

        done_tx.send(()).unwrap();
        worker.join().unwrap().unwrap();
    }

    #[test]
    fn unnamed_connection_keeps_empty_name_separate_from_authenticated_metadata() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("connections.json");
        let entry = SavedConnection {
            name: String::new(),
            alias: String::new(),
            url: "ws://192.0.2.77:8080".into(),
            initial_session: String::new(),
            hostname: "MyMac".into(),
            platform: "macos".into(),
            username: "developer".into(),
            remember: false,
            chromium_stream: StreamQuality::default(),
        };
        upsert_connection(&path, entry).unwrap();
        let saved = load_connections(&path).unwrap();
        assert_eq!(saved.len(), 1);
        assert!(saved[0].name.is_empty(), "hostname must not become an explicit alias");
        assert_eq!(saved[0].hostname, "MyMac");
        assert_eq!(saved[0].platform, "macos");
        assert_eq!(saved[0].username, "developer");

        // Post-auth identity updates also keep an empty explicit alias empty.
        let bare: SavedConnection = serde_json::from_value(json!({
            "name": "",
            "url": "ws://192.0.2.78:8080",
        }))
        .unwrap();
        upsert_connection(&path, bare).unwrap();
        update_server_identity(&path, "ws://192.0.2.78:8080", "MyMac", "macos", "developer").unwrap();
        let reloaded = load_connections(&path).unwrap();
        let second = reloaded.iter().find(|c| c.url == "ws://192.0.2.78:8080").unwrap();
        assert!(second.name.is_empty());
        assert_eq!(second.hostname, "MyMac");
        assert_eq!(second.platform, "macos");
        assert_eq!(second.username, "developer");
    }

    #[test]
    fn editing_a_server_keeps_what_signing_in_learned() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("connections.json");
        let entry = |name: &str, url: &str| serde_json::from_value::<SavedConnection>(json!({"name": name, "url": url})).unwrap();
        let (old, new) = ("ws://192.0.2.78:8080", "ws://192.0.2.79:8080");
        upsert_connection(&path, entry("Desk", old)).unwrap();
        update_server_identity(&path, old, "MyMac", "macos", "developer").unwrap();
        for (name, url, previous) in [("Desk local", old, old), ("Desk local", new, old), ("Again", new, new)] {
            let saved = put_connection(&path, entry(name, url), Some(previous)).unwrap();
            assert_eq!((saved.name.as_str(), saved.platform.as_str(), saved.hostname.as_str(), saved.username.as_str()),
                (name, "macos", "MyMac", "developer"));
            assert_eq!(load_connections(&path).unwrap()[0].platform, "macos");
        }
        update_server_identity(&path, new, "Box", "linux", "developer").unwrap();
        assert_eq!(load_connections(&path).unwrap()[0].platform, "linux", "Signing in to another machine replaces it");
    }

    #[test]
    fn server_identity_updates_preserve_custom_name_and_clear_unavailable_metadata() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("connections.json");
        let url = "ws://127.0.0.1:49881";
        let initial: SavedConnection = serde_json::from_value(json!({
            "name": "",
            "url": url,
            "remember": false
        }))
        .unwrap();
        upsert_connection(&path, initial).unwrap();

        update_server_identity(&path, url, "MyMac", "macos", "developer").unwrap();
        let mut current = load_connections(&path).unwrap().remove(0);
        assert!(current.name.is_empty());
        assert_eq!(current.hostname, "MyMac");
        assert_eq!(current.alias, "mymac");
        assert_eq!(current.platform, "macos");
        assert_eq!(current.username, "developer");

        // A user-assigned custom display name and generated CLI alias survive hostname changes.
        current.name = "Work Mac".into();
        put_connection(&path, current, Some(url)).unwrap();
        update_server_identity(&path, url, "RenamedMac", "macos", "developer").unwrap();
        let renamed = load_connections(&path).unwrap().remove(0);
        assert_eq!(renamed.name, "Work Mac");
        assert_eq!(renamed.alias, "mymac");
        assert_eq!(renamed.hostname, "RenamedMac");

        // Unavailable platform/username clears previously cached metadata.
        update_server_identity(&path, url, "RenamedMac", "", "").unwrap();
        let cleared = load_connections(&path).unwrap().remove(0);
        assert_eq!(cleared.name, "Work Mac");
        assert!(cleared.platform.is_empty());
        assert!(cleared.username.is_empty());
    }

    #[test]
    fn blank_and_whitespace_addresses_are_rejected_without_creating_entries() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("connections.json");
        for blank in ["", "   ", "\t\n"] {
            let entry = SavedConnection {
                name: String::new(),
                alias: String::new(),
                url: blank.into(),
                initial_session: String::new(),
                hostname: String::new(),
                platform: String::new(),
                username: String::new(),
                remember: false,
                chromium_stream: StreamQuality::default(),
            };
            assert!(write_connection(&path, entry.clone(), ConnectionWrite::Upsert).is_err(), "{blank:?}");
            assert!(write_connection(&path, entry.clone(), ConnectionWrite::Insert).is_err(), "{blank:?}");
            assert!(write_connection(&path, entry, ConnectionWrite::Edit(blank)).is_err(), "{blank:?}");
        }
        assert!(load_connections(&path).unwrap().is_empty());
    }

    #[test]
    fn stream_quality_roundtrip_removal_and_bounds_preserve_existing_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("connections.json");

        // Auto and explicit stream preferences survive 3 consecutive load/edit/save cycles.
        for stream in [
            StreamQuality { max_height: 0, fps: 0, bitrate_kbps: 0 },
            StreamQuality { max_height: 1440, fps: 30, bitrate_kbps: 12000 },
        ] {
            let url = format!("ws://roundtrip-{}.example.test:7183", stream.max_height);
            let initial = SavedConnection {
                name: String::new(),
                alias: String::new(),
                url: url.clone(),
                initial_session: String::new(),
                hostname: String::new(),
                platform: String::new(),
                username: String::new(),
                remember: false,
                chromium_stream: stream,
            };
            upsert_connection(&path, initial).unwrap();
            for cycle in 0..3 {
                let mut loaded = load_connections(&path)
                    .unwrap()
                    .into_iter()
                    .find(|c| c.url == url)
                    .unwrap();
                loaded.hostname = format!("server-{cycle}");
                upsert_connection(&path, loaded.clone()).unwrap();
                let persisted = load_connections(&path)
                    .unwrap()
                    .into_iter()
                    .find(|c| c.url == url)
                    .unwrap();
                assert_eq!(persisted.hostname, loaded.hostname);
                assert_eq!(persisted.chromium_stream, stream);
            }
        }

        // Removing one saved server preserves another server's chromium_stream preferences.
        let remove_path = directory.path().join("remove-connections.json");
        let kept_quality = StreamQuality { max_height: 720, fps: 60, bitrate_kbps: 0 };
        for server in ["keep-quality", "remove-quality"] {
            let entry = SavedConnection {
                name: String::new(),
                alias: String::new(),
                url: format!("ws://{server}.example.test:7183"),
                initial_session: String::new(),
                hostname: String::new(),
                platform: String::new(),
                username: String::new(),
                remember: false,
                chromium_stream: kept_quality,
            };
            upsert_connection(&remove_path, entry).unwrap();
        }
        assert!(remove_connection(&remove_path, "ws://remove-quality.example.test:7183").unwrap());
        let remaining = load_connections(&remove_path).unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].url, "ws://keep-quality.example.test:7183");
        assert_eq!(remaining[0].chromium_stream, kept_quality);

        // Out-of-range StreamQuality limits fail both single-entry and bulk saves without touching disk.
        let bounds_path = directory.path().join("bounds-connections.json");
        let valid = SavedConnection {
            name: String::new(),
            alias: String::new(),
            url: "ws://validate-quality.example.test:7183".into(),
            initial_session: String::new(),
            hostname: String::new(),
            platform: String::new(),
            username: String::new(),
            remember: false,
            chromium_stream: StreamQuality { max_height: 1080, fps: 60, bitrate_kbps: 8000 },
        };
        upsert_connection(&bounds_path, valid.clone()).unwrap();
        let before = fs::read(&bounds_path).unwrap();
        for invalid in [
            StreamQuality { max_height: 2161, fps: 60, bitrate_kbps: 8000 },
            StreamQuality { max_height: 1080, fps: 61, bitrate_kbps: 8000 },
            StreamQuality { max_height: 1080, fps: 60, bitrate_kbps: 200_001 },
        ] {
            let mut single = valid.clone();
            single.chromium_stream = invalid;
            let err = upsert_connection(&bounds_path, single).unwrap_err();
            assert!(err.to_string().contains("Invalid Chromium stream quality"), "{err}");
            assert_eq!(fs::read(&bounds_path).unwrap(), before);

            let mut extra = valid.clone();
            extra.url = "ws://validate-quality-batch.example.test:7183".into();
            extra.chromium_stream = invalid;
            let batch_err = save_connections(&bounds_path, &[valid.clone(), extra]).unwrap_err();
            assert!(batch_err.to_string().contains("Invalid Chromium stream quality"), "{batch_err}");
            assert_eq!(fs::read(&bounds_path).unwrap(), before);
        }
    }

    #[test]
    fn stream_quality_schema_requires_integers_and_known_fields_without_overwriting_corrupt_file() {
        for bad in [
            json!({"max_height": -1}),
            json!({"fps": 0.0}),
            json!({"fps": 0.5}),
            json!({"fps": true}),
            json!({"fps": "0"}),
            json!({"obsolete_limit": 0}),
        ] {
            assert!(
                serde_json::from_value::<SavedConnection>(json!({
                    "name": "",
                    "url": "ws://example.test:7183",
                    "chromium_stream": bad,
                }))
                .is_err(),
                "must reject invalid chromium_stream {bad}"
            );
        }

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("strict-connections.json");
        let valid: SavedConnection = serde_json::from_value(json!({
            "name": "",
            "url": "ws://strict-document.example.test:7183",
        }))
        .unwrap();
        for malformed in [
            &br#"[{"name":"","url":"ws://example.test:7183","chromium_stream":{"fps":0.0}}]"#[..],
            &br#"[{"name":"","url":"ws://example.test:7183","workspace":"main","chromium_stream":{"fps":0.0}}]"#[..],
        ] {
            fs::write(&path, malformed).unwrap();
            assert!(load_connections(&path).is_err());
            assert!(upsert_connection(&path, valid.clone()).is_err());
            assert_eq!(fs::read(&path).unwrap(), malformed);
        }
    }

    #[test]
    fn failed_network_send_returns_not_connected_without_advancing_channel_sequence() {
        let (address, _, worker) = serve(false, |socket, channel| {
            assert_eq!(opened(channel, socket.read()?)?, json!({"ok": true}));
            Ok(())
        });
        let mut connection = connect_test(&format!("ws://{address}"));
        let ClientTransport::Network(peer) = &mut connection else { unreachable!() };
        peer.failed = true;
        assert_eq!(
            peer.send(Packet::Text(b"late update".to_vec())).unwrap_err().kind(),
            io::ErrorKind::NotConnected
        );
        assert_eq!(
            peer.send(Packet::Binary(vec![1])).unwrap_err().kind(),
            io::ErrorKind::NotConnected
        );
        assert_eq!(peer.read().unwrap_err().kind(), io::ErrorKind::NotConnected);

        // If either rejected send had sealed a record, the implicit nonce counter
        // would have advanced and the server would reject this first real record.
        peer.failed = false;
        connection.send(Packet::Text(br#"{"ok":true}"#.to_vec())).unwrap();
        connection.flush().unwrap();
        worker.join().unwrap().unwrap();
    }

    #[test]
    fn reconnect_advertises_configured_chromium_stream_limits() {
        let limits = json!({"max_height": 360, "fps": 30, "bitrate_kbps": 2000});
        let mut capabilities = serde_json::Map::new();
        capabilities.insert("chromium_stream".into(), limits.clone());

        for epoch in ["initial", "initial", "replacement"] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let expected = limits.clone();
            let worker = thread::spawn(move || -> Result<()> {
                let (tcp, _) = listener.accept()?;
                tcp.set_read_timeout(Some(Duration::from_secs(5)))?;
                let mut socket = tungstenite::accept(tcp)?;
                let start: Value = serde_json::from_str(socket.read()?.to_text()?)?;
                assert_eq!(start["type"], "auth_start");
                assert_eq!(start["chromium_stream"], expected);
                let mut server = auth::Server::new(auth::Config::default(), "test-secret-password")
                    .map_err(anyhow::Error::msg)?;
                let context = auth::wire::context(&start).map_err(anyhow::Error::msg)?;
                let (pending, message) = server
                    .start(start["message"].as_str().unwrap(), &context)
                    .map_err(anyhow::Error::msg)?;
                socket.send(Message::Text(
                    json!({"type":"auth_challenge","message":message}).to_string().into(),
                ))?;
                let finish: Value = serde_json::from_str(socket.read()?.to_text()?)?;
                let key = pending
                    .finish(finish["message"].as_str().unwrap())
                    .map_err(anyhow::Error::msg)?;
                let mut channel = key.channel(auth::Role::Server);
                socket.send(sealed(
                    &mut channel,
                    json!({
                        "type": "ready",
                        "version": graffitty_protocol::VERSION,
                        "workspace": "",
                        "epoch": epoch,
                        "hostname": "Build Host",
                    }),
                ))?;
                Ok(())
            });

            let Authentication::Connected(connection) = authenticate_with_capabilities(
                &format!("ws://{address}"),
                "test-secret-password",
                None,
                &capabilities,
            )
            .unwrap()
            else {
                panic!("Unexpected 2FA");
            };
            assert_eq!(connection.remote_ready()["hostname"], "Build Host");
            drop(connection);
            worker.join().unwrap().unwrap();
        }
    }

    #[test]
    fn handshake_close_codes_stop_retrying_protocol_and_server_failures_and_preserve_reason() {
        use tungstenite::protocol::{Role, frame::coding::CloseCode};
        let cases = [
            (CloseCode::Protocol, "Formatter hyperlink cell mismatch", false),
            (CloseCode::Error, "Formatter hyperlink cell mismatch", false),
            (CloseCode::Policy, "Session not found: $4", false),
            (CloseCode::Restart, "Server restarting", true),
        ];
        for (code, reason, retryable) in cases {
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            let (server, _) = listener.accept().unwrap();
            let mut peer = WebSocket::from_raw_socket(server, Role::Server, None);
            let mut handshake = Handshake {
                socket: WebSocket::from_raw_socket(MaybeTlsStream::Plain(client), Role::Client, None),
                channel: None,
            };
            peer.send(Message::Close(Some(CloseFrame {
                code,
                reason: reason.to_owned().into(),
            })))
            .unwrap();
            let error = handshake
                .read_json(Instant::now() + Duration::from_secs(5))
                .unwrap_err();
            assert_eq!(error.to_string(), reason, "{code:?}");
            assert_eq!(interrupted_login(&error), retryable, "{code:?}");
            assert!(!rejected_login(&error), "{code:?}");
        }
    }
}
