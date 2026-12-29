//! The client's encrypted UDP chromium video datagram receiver.
//!
//! A worker thread receives, reassembles, and reports losses independently of
//! the UI frame rate; `NetworkPeer::read` drains completed GRT2 chromium
//! messages alongside WebSocket records.
use graffitty_remote_auth as auth;
use graffitty_video_datagram as wire;
use std::{
    collections::{BTreeMap, VecDeque},
    io,
    net::{IpAddr, SocketAddr, UdpSocket},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

/// Hellos probe the path until the owner answers, then keep it alive.
const PROBE: Duration = Duration::from_millis(250);
const KEEPALIVE: Duration = Duration::from_secs(1);
/// Without replies for this long the path is no longer confirmed.
const SILENT: Duration = Duration::from_secs(3);
/// Queued complete messages; older ones drop and the decoder requests a keyframe.
const QUEUE: usize = 256;

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    pending: AtomicBool,
    status_changed: AtomicBool,
    queue: Mutex<ReceiveQueue>,
    status: Mutex<Status>,
}

#[derive(Default)]
struct ReceiveQueue {
    messages: VecDeque<(Instant, Vec<u8>)>,
    abandoned: BTreeMap<u64, u64>,
}

impl Shared {
    fn record_abandoned(&self, frames: Vec<(u64, u64)>) {
        if frames.is_empty() { return; }
        let mut queue = self.queue.lock().unwrap();
        for (session, frame) in frames {
            let last = queue.abandoned.entry(session).or_default();
            *last = (*last).max(frame);
        }
        self.pending.store(true, Ordering::Release);
    }
}

/// Lock-free readiness probe for `Readiness::Network`, waking the event loop
/// when UDP chromium frames arrive or transport confirmation state changes.
#[derive(Clone)]
pub struct DatagramReadiness {
    shared: Arc<Shared>,
}

impl DatagramReadiness {
    pub fn is_ready(&self) -> bool {
        self.shared.pending.load(Ordering::Acquire)
            || self.shared.status_changed.load(Ordering::Acquire)
    }
}

#[derive(Default, Clone, Copy)]
pub(crate) struct Status {
    pub confirmed: bool,
    pub confirmed_once: bool,
    pub round_trip: Option<Duration>,
    pub stats: wire::ReceiverStats,
    pub dropped: u64,
}

pub(crate) struct VideoDatagramLink {
    shared: Arc<Shared>,
    #[cfg(unix)]
    interrupt: Option<std::os::unix::net::UnixStream>,
    worker: Option<thread::JoinHandle<()>>,
}

impl VideoDatagramLink {
    #[cfg(test)]
    pub(crate) fn with_abandoned(frames: Vec<(u64, u64)>) -> Self {
        let shared = Arc::new(Shared::default());
        shared.record_abandoned(frames);
        shared.status_changed.store(true, Ordering::Release);
        Self { shared, #[cfg(unix)] interrupt: None, worker: None }
    }

    #[cfg(test)]
    pub(crate) fn with_messages(messages: Vec<Vec<u8>>) -> Self {
        let shared = Arc::new(Shared::default());
        shared.queue.lock().unwrap().messages.extend(messages.into_iter().map(|message| (Instant::now(), message)));
        shared.pending.store(true, Ordering::Release);
        Self { shared, #[cfg(unix)] interrupt: None, worker: None }
    }

    pub fn start(cipher: auth::Datagram, host: IpAddr, port: u16, ssrc: u32) -> io::Result<Self> {
        let local: SocketAddr = if host.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" }
            .parse()
            .unwrap();
        let socket = UdpSocket::bind(local)?;
        socket.connect(SocketAddr::new(host, port))?;
        #[cfg(unix)]
        let (interrupt, shutdown) = std::os::unix::net::UnixStream::pair()?;
        // `readable` does the waiting. A packet the kernel drops after reporting
        // it must not block the worker, which also has to notice stop().
        #[cfg(unix)]
        socket.set_nonblocking(true)?;
        #[cfg(not(unix))]
        socket.set_read_timeout(Some(Duration::from_millis(4)))?;
        enlarge_receive_buffer(&socket);
        let shared = Arc::new(Shared::default());
        let worker = {
            let shared = shared.clone();
            thread::Builder::new()
                .name("video-datagrams".into())
                .spawn(move || run(socket, wire::Receiver::new(cipher, ssrc), &shared, #[cfg(unix)] shutdown))?
        };
        Ok(Self {
            shared,
            #[cfg(unix)]
            interrupt: Some(interrupt),
            worker: Some(worker),
        })
    }

    pub fn readiness(&self) -> DatagramReadiness {
        DatagramReadiness { shared: self.shared.clone() }
    }

    /// Pops the oldest complete message together with its arrival timestamp
    /// so callers can compute queue wait (`held_ms`) via `arrived.elapsed()`.
    #[allow(dead_code)]
    pub fn pop_message_with_arrival(&self) -> Option<(Instant, Vec<u8>)> {
        let mut queue = self.shared.queue.lock().unwrap();
        let item = queue.messages.pop_front();
        if queue.messages.is_empty() && queue.abandoned.is_empty() {
            self.shared.pending.store(false, Ordering::Release);
        }
        item
    }

    /// Pops the oldest complete message and its queue wait in milliseconds
    /// (`held_ms`), matching `VideoDatagramLink.message_ages()`.
    #[allow(dead_code)]
    pub fn pop_message_held_ms(&self) -> Option<(Vec<u8>, u64)> {
        self.pop_message_with_arrival().map(|(arrived, bytes)| {
            let held_ms = arrived.elapsed().as_millis().min(u64::MAX as u128) as u64;
            (bytes, held_ms)
        })
    }

    #[allow(dead_code)]
    pub fn pop_message(&self) -> Option<Vec<u8>> {
        self.pop_message_with_arrival().map(|(_, bytes)| bytes)
    }

    pub fn take_abandoned(&self) -> BTreeMap<u64, u64> {
        let mut queue = self.shared.queue.lock().unwrap();
        let abandoned = std::mem::take(&mut queue.abandoned);
        if queue.messages.is_empty() {
            self.shared.pending.store(false, Ordering::Release);
        }
        abandoned
    }

    pub fn take_status_changed(&self) -> bool {
        self.shared.status_changed.swap(false, Ordering::AcqRel)
    }

    pub fn status(&self) -> Status {
        *self.shared.status.lock().unwrap()
    }

    pub fn stop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        #[cfg(unix)]
        drop(self.interrupt.take());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for VideoDatagramLink {
    fn drop(&mut self) {
        self.stop();
    }
}

fn emulated_loss() -> u64 {
    std::env::var("GRAFFITTY_TEST_DATAGRAM_LOSS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
        .min(90)
}

/// End-to-end tests emulate a narrow path such as a VPN tunnel: datagrams
/// beyond `GRAFFITTY_TEST_DATAGRAM_RATE` bytes per second wait in a shallow
/// drop-tail queue, and overflow is lost like a full tunnel's.
///
/// Every datagram also takes `GRAFFITTY_TEST_DATAGRAM_DELAY` milliseconds to
/// cross it.
struct Bottleneck {
    rate: f64,
    budget: f64,
    at: Instant,
    delay: Duration,
    queue: VecDeque<(Instant, Vec<u8>)>,
    queued: usize,
}

/// About 128 full datagrams: a tunnel's short queue, not a router's buffer.
const BOTTLENECK_QUEUE: usize = 128 * 1200;

impl Bottleneck {
    fn from_environment() -> Option<Self> {
        let rate: f64 = std::env::var("GRAFFITTY_TEST_DATAGRAM_RATE")
            .ok()?
            .parse()
            .ok()?;
        let delay = std::env::var("GRAFFITTY_TEST_DATAGRAM_DELAY")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        Self::new(rate, Duration::from_millis(delay))
    }

    fn new(rate: f64, delay: Duration) -> Option<Self> {
        (rate > 0.0).then(|| Self {
            rate,
            budget: 0.0,
            at: Instant::now(),
            delay,
            queue: VecDeque::new(),
            queued: 0,
        })
    }

    fn admit(&mut self, packet: &[u8]) {
        self.admit_at(packet, Instant::now());
    }

    fn admit_at(&mut self, packet: &[u8], now: Instant) {
        if self.queued + packet.len() <= BOTTLENECK_QUEUE {
            self.queued += packet.len();
            self.queue.push_back((now + self.delay, packet.to_vec()));
        }
    }

    fn release(&mut self, now: Instant) -> Vec<Vec<u8>> {
        self.budget = (self.budget
            + now.saturating_duration_since(self.at).as_secs_f64() * self.rate)
            .min(4.0 * 1200.0);
        self.at = now;
        let mut released = Vec::new();
        while self
            .queue
            .front()
            .is_some_and(|(due, packet)| *due <= now && packet.len() as f64 <= self.budget)
        {
            let (_, packet) = self.queue.pop_front().unwrap();
            self.budget -= packet.len() as f64;
            self.queued -= packet.len();
            released.push(packet);
        }
        released
    }
}

#[cfg(unix)]
fn readable(socket: &UdpSocket, shutdown: &std::os::unix::net::UnixStream, wait: Duration) -> bool {
    use std::os::fd::AsRawFd;
    let mut fds = [socket.as_raw_fd(), shutdown.as_raw_fd()].map(|fd| libc::pollfd {
        fd, events: libc::POLLIN, revents: 0,
    });
    // Both descriptors stay owned by this thread. Closing the other end wakes stop().
    unsafe { libc::poll(fds.as_mut_ptr(), 2, wait.as_nanos().div_ceil(1_000_000) as i32) };
    // Linux reports a refused port as POLLERR alone. Only a read clears it, so
    // ignoring it would spin.
    fds[0].revents != 0
}

fn run(socket: UdpSocket, mut receiver: wire::Receiver, shared: &Shared,
       #[cfg(unix)] shutdown: std::os::unix::net::UnixStream) {
    let mut buffer = [0u8; 2048];
    let loss = emulated_loss();
    let mut bottleneck = Bottleneck::from_environment();
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut hello_at: Option<Instant> = None;
    let mut replied: Option<Instant> = None;
    while !shared.stop.load(Ordering::Relaxed) {
        let now = Instant::now();
        let confirmed = replied.is_some_and(|at| now.saturating_duration_since(at) < SILENT);
        let interval = if confirmed { KEEPALIVE } else { PROBE };
        if hello_at.is_none_or(|at| now.saturating_duration_since(at) >= interval) {
            if let Ok(hello) = receiver.hello(now, confirmed) {
                let _ = socket.send(&hello);
            }
            hello_at = Some(now);
        }
        let mut arrived = Vec::new();
        // Keep the existing recovery cadence only while loss or simulated delay is pending.
        #[cfg(unix)]
        let ready = {
            let next = hello_at.unwrap() + interval;
            let deadline = replied.filter(|_| confirmed).map_or(next, |at| next.min(at + SILENT));
            let mut wait = deadline.saturating_duration_since(Instant::now());
            if receiver.needs_recovery() || bottleneck.as_ref().is_some_and(|b| !b.queue.is_empty()) {
                wait = wait.min(Duration::from_millis(4));
            }
            readable(&socket, &shutdown, wait)
        };
        #[cfg(not(unix))]
        let ready = true;
        match ready.then(|| socket.recv(&mut buffer)).transpose() {
            Ok(Some(_))
                if loss > 0 && {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    seed % 100 < loss
                } => {}
            Ok(Some(len)) => match &mut bottleneck {
                Some(bottleneck) => bottleneck.admit(&buffer[..len]),
                None => arrived.push(buffer[..len].to_vec()),
            },
            Ok(None) | Err(_) => {}
        }
        if let Some(bottleneck) = &mut bottleneck {
            arrived.extend(bottleneck.release(Instant::now()));
        }
        for packet in arrived {
            if let Ok(wire::Received::Reply(_)) = receiver.receive(&packet, Instant::now()) {
                if !confirmed {
                    hello_at = None;
                }
                replied = Some(Instant::now());
            }
        }
        if let Ok(reports) = receiver.poll(Instant::now()) {
            for report in reports {
                let _ = socket.send(&report);
            }
        }
        let abandoned = receiver.take_abandoned();
        shared.record_abandoned(abandoned);
        let ready = receiver.take();
        let mut dropped = 0;
        if !ready.is_empty() {
            let mut queue = shared.queue.lock().unwrap();
            let messages = &mut queue.messages;
            let arrived = Instant::now();
            messages.extend(ready.into_iter().map(|message| (arrived, message)));
            while messages.len() > QUEUE {
                messages.pop_front();
                dropped += 1;
            }
            shared.pending.store(true, Ordering::Release);
        }
        let mut status = shared.status.lock().unwrap();
        let after = Instant::now();
        let was_confirmed = status.confirmed;
        status.confirmed = replied.is_some_and(|at| after.saturating_duration_since(at) < SILENT);
        if status.confirmed {
            status.confirmed_once = true;
        }
        if status.confirmed != was_confirmed {
            shared.status_changed.store(true, Ordering::Release);
        }
        status.round_trip = receiver.round_trip();
        status.stats = receiver.stats;
        status.dropped += dropped;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Publishes complete messages the way `run` does: one queue lock, then
    /// the readiness flag.
    fn publish(shared: &Shared, ready: Vec<Vec<u8>>) {
        let mut queue = shared.queue.lock().unwrap();
        let arrived = Instant::now();
        queue.messages.extend(ready.into_iter().map(|message| (arrived, message)));
        while queue.messages.len() > QUEUE { queue.messages.pop_front(); }
        shared.pending.store(true, Ordering::Release);
    }

    #[test]
    fn readiness_stays_set_until_both_messages_and_losses_are_drained() {
        for messages_first in [true, false] {
            let link = VideoDatagramLink::with_messages(vec![]);
            let ready = link.readiness();
            // An empty drain clears readiness.
            assert_eq!(link.pop_message(), None);
            assert!(!ready.is_ready());
            publish(&link.shared, vec![vec![1]]);
            link.shared.record_abandoned(vec![(1, 2)]);
            if messages_first {
                assert_eq!(link.pop_message(), Some(vec![1]));
                assert!(ready.is_ready(), "a loss is still waiting");
                assert_eq!(link.take_abandoned(), BTreeMap::from([(1, 2)]));
            } else {
                assert_eq!(link.take_abandoned(), BTreeMap::from([(1, 2)]));
                assert!(ready.is_ready(), "a message is still waiting");
                assert_eq!(link.pop_message(), Some(vec![1]));
            }
            assert!(!ready.is_ready(), "nothing left to read");
            assert_eq!(link.pop_message(), None);
            assert!(link.take_abandoned().is_empty());
        }
    }

    #[test]
    fn racing_drains_preserve_readiness_for_remaining_messages_and_losses() {
        let link = VideoDatagramLink::with_messages(vec![]);
        let ready = link.readiness();
        let step = Duration::from_secs(5);
        thread::scope(|scope| {
            let (start, go) = std::sync::mpsc::sync_channel::<u64>(0);
            let (done, published) = std::sync::mpsc::sync_channel(0);
            let shared = &link.shared;
            scope.spawn(move || {
                for index in go {
                    publish(shared, vec![u64::to_le_bytes(index).to_vec()]);
                    shared.record_abandoned(vec![(1, index + 1)]);
                    if done.send(()).is_err() { return; }
                }
            });
            for index in 0..4096u64 {
                start.send(index).unwrap();
                // These drains race the publisher; either order must keep readiness.
                let early = link.pop_message();
                let lost = link.take_abandoned();
                published.recv_timeout(step).expect("publisher stalled");
                assert_eq!(ready.is_ready(), early.is_none() || lost.is_empty(), "index {index}");
                assert_eq!(early.or_else(|| link.pop_message()), Some(index.to_le_bytes().to_vec()));
                if lost.is_empty() {
                    assert!(ready.is_ready());
                    assert_eq!(link.take_abandoned().get(&1), Some(&(index + 1)));
                } else {
                    assert_eq!(lost.get(&1), Some(&(index + 1)));
                }
                assert!(!ready.is_ready(), "index {index}");
            }
            drop(start);
        });
    }

    #[cfg(unix)]
    #[test]
    fn shutdown_interrupts_a_quiet_socket() {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let (stop, listener) = std::os::unix::net::UnixStream::pair().unwrap();
        let until = Instant::now() + Duration::from_secs(1);
        drop(stop);
        assert!(!readable(&socket, &listener, Duration::from_secs(2)));
        assert!(Instant::now() < until);
    }

    #[test]
    fn datagram_link_probes_and_receives_roundtrip_frame() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        server.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let server_addr = server.local_addr().unwrap();
        let password = "video-datagram-test-password";
        let mut auth_server = auth::Server::new(auth::Config::default(), password).unwrap();
        let (auth_client, m1) = auth::Client::start(password, b"test").unwrap();
        let (pending, m2) = auth_server.start(&m1, b"test").unwrap();
        let (client_key, m3) = auth_client.finish(&m2).unwrap();
        let server_key = pending.finish(&m3).unwrap();
        let ssrc = 0x1234_5678;

        let mut link = VideoDatagramLink::start(
            client_key.datagram(auth::Role::Client),
            server_addr.ip(),
            server_addr.port(),
            ssrc,
        )
        .unwrap();

        let mut sender = wire::Sender::new(server_key.datagram(auth::Role::Server), ssrc);
        let mut buf = [0u8; 2048];
        let (len, peer) = server.recv_from(&mut buf).unwrap();
        let feedback = sender.open(&buf[..len]).unwrap();
        let reply = sender
            .reply(&feedback.hello.expect("hello should be present"))
            .unwrap();
        server.send_to(&reply, peer).unwrap();

        let payload = b"GRT2-test-chromium-frame".to_vec();
        let now = Instant::now();
        sender.send(99, 1, payload.clone(), now).unwrap();
        sender.set_rate(1e12);
        sender
            .poll(now + Duration::from_secs(1), |pkt| {
                server.send_to(pkt, peer).map(|_| ())
            })
            .unwrap();

        let deadline = Instant::now() + Duration::from_secs(2);
        let mut got = None;
        while Instant::now() < deadline {
            if let Some(msg) = link.pop_message() {
                got = Some(msg);
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(got.as_deref(), Some(&payload[..]));
        assert!(link.status().confirmed);
        assert!(link.status().confirmed_once);
        link.stop();
    }

    #[test]
    fn bottleneck_enforces_delay_rate_and_drop_tail() {
        let start = Instant::now();
        let mut bottleneck = Bottleneck::new(1000.0, Duration::from_millis(50)).unwrap();
        bottleneck.at = start;
        bottleneck.admit_at(&[1u8; 500], start);
        assert!(bottleneck.release(start + Duration::from_millis(25)).is_empty());
        // After 50 ms delay, budget is 50 bytes (< 500), so packet still waits for rate.
        assert!(bottleneck.release(start + Duration::from_millis(50)).is_empty());
        // After 500 ms total, budget is 500 bytes and due time passed.
        let released = bottleneck.release(start + Duration::from_millis(500));
        assert_eq!(released.len(), 1);
        assert_eq!(released[0].len(), 500);

        // Drop-tail caps queued bytes at BOTTLENECK_QUEUE.
        let packet = vec![2u8; 1200];
        for _ in 0..200 {
            bottleneck.admit_at(&packet, start + Duration::from_millis(500));
        }
        assert!(bottleneck.queued <= BOTTLENECK_QUEUE);
        assert_eq!(bottleneck.queue.len(), BOTTLENECK_QUEUE / 1200);
    }

    #[test]
    fn datagram_link_recovers_lost_fragments_over_udp_with_parity_and_retransmission() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        server.set_read_timeout(Some(Duration::from_millis(25))).unwrap();
        let server_addr = server.local_addr().unwrap();
        let password = "video-datagram-loss-recovery";
        let mut auth_server = auth::Server::new(auth::Config::default(), password).unwrap();
        let (auth_client, m1) = auth::Client::start(password, b"loss-test").unwrap();
        let (pending, m2) = auth_server.start(&m1, b"loss-test").unwrap();
        let (client_key, m3) = auth_client.finish(&m2).unwrap();
        let server_key = pending.finish(&m3).unwrap();
        let ssrc = 0x2468_ace0;

        let mut link = VideoDatagramLink::start(
            client_key.datagram(auth::Role::Client),
            server_addr.ip(),
            server_addr.port(),
            ssrc,
        )
        .unwrap();

        let mut sender = wire::Sender::new(server_key.datagram(auth::Role::Server), ssrc);
        sender.set_rate(1e12);
        let mut buf = [0u8; 2048];
        let deadline = Instant::now() + Duration::from_secs(3);
        let peer = loop {
            assert!(Instant::now() < deadline, "did not receive UDP hello");
            if let Ok((len, peer)) = server.recv_from(&mut buf) {
                let feedback = sender.open(&buf[..len]).unwrap();
                if let Some(hello) = feedback.hello {
                    let reply = sender.reply(&hello).unwrap();
                    server.send_to(&reply, peer).unwrap();
                    break peer;
                }
            }
        };

        // Frame 1: 5 data shards + 2 parity shards; dropping 1 data shard must rebuild via parity
        // without needing any NACK round trip.
        let frame1: Vec<u8> = (0..wire::FRAGMENT_DATA * 5).map(|i| (i % 251) as u8).collect();
        let now = Instant::now();
        sender.send(77, 1, frame1.clone(), now).unwrap();
        let mut pkts1 = Vec::new();
        sender
            .poll(now + Duration::from_secs(1), |pkt| {
                pkts1.push(pkt.to_vec());
                Ok(())
            })
            .unwrap();
        assert_eq!(pkts1.len(), 5 + wire::parity(5));
        for pkt in &pkts1[1..] {
            server.send_to(pkt, peer).unwrap();
        }

        let wait_frame = |link: &VideoDatagramLink, expected: &[u8]| {
            let limit = Instant::now() + Duration::from_secs(3);
            loop {
                if let Some((bytes, _held_ms)) = link.pop_message_held_ms() {
                    assert_eq!(bytes.as_slice(), expected);
                    return;
                }
                assert!(Instant::now() < limit, "timed out waiting for recovered datagram frame");
                thread::sleep(Duration::from_millis(5));
            }
        };
        wait_frame(&link, &frame1);
        let after_parity = {
            let status_deadline = Instant::now() + Duration::from_secs(2);
            loop {
                let status = link.status();
                if status.stats.frames >= 1 {
                    break status;
                }
                assert!(
                    Instant::now() < status_deadline,
                    "timed out waiting for datagram status after frame 1: {:?}",
                    status.stats
                );
                thread::sleep(Duration::from_millis(5));
            }
        };
        assert!(after_parity.confirmed);
        assert!(after_parity.stats.recovered >= 1, "{:?}", after_parity.stats);
        assert_eq!(after_parity.stats.nacked, 0, "{:?}", after_parity.stats);

        // Frame 2: drop 3 data shards (> 2 parity) so the receiver must NACK and the sender
        // must retransmit the missing shard(s) over UDP to complete the frame intact.
        let frame2: Vec<u8> = (0..wire::FRAGMENT_DATA * 5).map(|i| ((i * 7 + 3) % 251) as u8).collect();
        let now2 = Instant::now();
        sender.send(77, 2, frame2.clone(), now2).unwrap();
        let mut pkts2 = Vec::new();
        sender
            .poll(now2 + Duration::from_secs(1), |pkt| {
                pkts2.push(pkt.to_vec());
                Ok(())
            })
            .unwrap();
        for pkt in &pkts2[3..] {
            server.send_to(pkt, peer).unwrap();
        }

        let limit = Instant::now() + Duration::from_secs(3);
        let mut got2 = None;
        while Instant::now() < limit {
            if let Ok((len, from)) = server.recv_from(&mut buf)
                && let Ok(feedback) = sender.open(&buf[..len])
            {
                if let Some(hello) = feedback.hello {
                    let reply = sender.reply(&hello).unwrap();
                    server.send_to(&reply, from).unwrap();
                }
                for nack in &feedback.nacks {
                    sender.nack(nack, Instant::now()).unwrap();
                }
                sender
                    .poll(Instant::now() + Duration::from_secs(1), |pkt| {
                        server.send_to(pkt, from).map(|_| ())
                    })
                    .unwrap();
            }
            if let Some((bytes, _held_ms)) = link.pop_message_held_ms() {
                got2 = Some(bytes);
                break;
            }
        }
        assert_eq!(got2.as_deref(), Some(frame2.as_slice()));
        link.stop();
        let final_status = link.status();
        assert_eq!(final_status.stats.frames, 2, "{:?}", final_status.stats);
        assert!(final_status.stats.recovered >= 1, "{:?}", final_status.stats);
        assert!(final_status.stats.nacked >= 1, "{:?}", final_status.stats);
        assert_eq!(final_status.stats.abandoned, 0, "{:?}", final_status.stats);
    }
}

fn enlarge_receive_buffer(socket: &UdpSocket) {
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        let bytes: libc::c_int = 4 * 1024 * 1024;
        unsafe {
            libc::setsockopt(
                socket.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_RCVBUF,
                (&bytes as *const libc::c_int).cast(),
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            );
        }
    }
    #[cfg(not(unix))]
    let _ = socket;
}
