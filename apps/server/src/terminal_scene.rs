//! Per-connection replication cursors. A replacement snapshot starts at
//! offset zero. Never splice new output into a partial transaction.
use crate::{Client, Error, Message, Session, packet, queue};
use graffitty_protocol::terminal_scene::{AssetChunk, AssetKey, Graphics, Transaction};
use graffitty_terminal_core::scene::Asset;
use serde_json::json;
use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
    time::{Duration, Instant},
};

const CHUNK: usize = 64 * 1024;
const SMALL_UPDATE: usize = 4 * 1024;
const QUIET: Duration = Duration::from_millis(50);

fn checkpoint_backlog(bytes: usize, session: &Session) -> bool {
    bytes > CHUNK && session.scene_ready() && bytes > session.scene_cells()
}

/// End-to-end credit, including bytes already accepted by the OS TCP buffer.
#[derive(Default)]
struct Flow {
    enabled: bool,
    local: bool,
    sequence: u64,
    outstanding: VecDeque<(u64, usize, bool)>,
    bytes: usize,
}
impl Flow {
    // Only the first local snapshot gets extra room. Keep subsequent
    // copies, deltas and assets from queuing megabytes ahead of input.
    fn window(&self, initial: bool) -> usize {
        if !self.local { 2 * CHUNK } else if initial { 32 * CHUNK } else { 8 * CHUNK }
    }
    fn slots(&self, initial: bool) -> usize {
        if self.local { self.window(initial) / CHUNK + 2 } else { 8 }
    }
    fn chunk(&self, initial: bool) -> usize {
        if !self.enabled { return CHUNK; }
        let window = self.window(initial);
        (CHUNK - SMALL_UPDATE / (window / CHUNK)).min((window - SMALL_UPDATE).saturating_sub(self.bytes))
    }

    fn small_credit(&self) -> usize {
        let initial = self.local && self.outstanding.iter().any(|&(_, _, first)| first);
        if self.outstanding.len() >= self.slots(initial) { return 0; }
        self.window(initial).saturating_sub(self.bytes).min(SMALL_UPDATE)
    }

    fn available(&self, initial: bool) -> bool {
        !self.enabled || (self.bytes <= self.window(initial) - CHUNK
            && self.outstanding.len() < self.slots(initial))
    }
    fn bulk_available(&self, initial: bool) -> bool {
        self.available(initial) && self.outstanding.len() < self.slots(initial) - 2
    }
    fn tag(&mut self, header: &mut serde_json::Value, bytes: usize, initial: bool) {
        if self.enabled {
            self.sequence += 1;
            header["flow"] = json!(self.sequence);
            self.outstanding.push_back((self.sequence, bytes, initial));
            self.bytes += bytes;
        }
    }
    fn acknowledge(&mut self, sequence: u64) {
        if sequence > self.sequence { return; }
        while self.outstanding.front().is_some_and(|(n, ..)| *n <= sequence) {
            self.bytes -= self.outstanding.pop_front().unwrap().1;
        }
    }
}
struct Pending {
    bytes: Arc<Vec<u8>>,
    offset: usize,
    revision: u64,
    base: u64,
    generation: u64,
    snapshot: bool,
    graphics: Graphics,
    columns: u16,
    rows: u16,
    exited: bool,
    limits: crate::spawn::TerminalLimits,
    graphics_bytes: usize,
}
#[derive(Default)]
struct Cursor {
    revision: u64,
    generation: u64,
    pending: Option<Pending>,
    graphics: Graphics,
    last_snapshot: Option<Instant>,
    snapshot_started: Option<Instant>,
    transfer_time: Duration,
}

impl Cursor {
    // While output outruns the ring, spend about 5% of a thread on
    // replacement copies. Deliver the final state as soon as output settles.
    fn defer_snapshot(&mut self, session: &Session, now: Instant) -> bool {
        let interval = Duration::from_secs(1).max(session.scene_capture_time * 20).max(self.transfer_time * 4);
        !session.exited && session.sync_hold().is_none()
            && now.duration_since(session.last_published) < QUIET
            && now.duration_since(*self.last_snapshot.get_or_insert(now)) < interval
    }
}

#[derive(Default)]
pub struct Replication {
    flow: Flow,
    last_terminal: Option<u64>,
    cursors: HashMap<u64, Cursor>,
    assets: VecDeque<(u64, Arc<Asset>, usize)>,
    #[cfg(target_os = "macos")]
    pub gpu: Option<graffitty_chromium_video::shared_gpu::Channel>,
    sequence: u64,
}

impl Replication {
    pub fn terminal_order(&self, sessions: &[u64]) -> Vec<u64> {
        let mut order = sessions.to_vec();
        if let Some(index) = self.last_terminal.and_then(|id| order.iter().position(|s| *s == id)) {
            let count = order.len();
            order.rotate_left((index + 1) % count);
        }
        order
    }
    pub fn enable_flow(&mut self, local: bool) {
        self.flow.enabled = true;
        self.flow.local = local;
    }
    pub fn acknowledge(&mut self, sequence: u64) { self.flow.acknowledge(sequence); }
    pub fn pending(&self) -> bool {
        // A full native mailbox is retried on the event loop's normal tick.
        // Spinning here would consume a CPU while the renderer is busy.
        #[cfg(target_os = "macos")]
        let byte_assets = self.gpu.as_ref().is_none_or(|gpu| !gpu.active());
        #[cfg(not(target_os = "macos"))]
        let byte_assets = true;
        (byte_assets && !self.assets.is_empty() && self.flow.bulk_available(false))
            || self.cursors.values().any(|c| c.pending.as_ref()
                .is_some_and(|p| self.flow.bulk_available(p.base == 0)))
    }
    pub fn retain(&mut self, sessions: &[u64]) {
        self.cursors.retain(|id, _| sessions.contains(id));
        self.assets.retain(|(id, ..)| sessions.contains(id));
    }
    pub fn subscribe(&mut self, sessions: &[u64]) {
        // Panes that stay subscribed keep their replicas, including partial snapshots.
        self.retain(sessions);
    }
    pub fn request(&mut self, session: u64, asset: Arc<Asset>) -> Result<(), Error> {
        if self
            .assets
            .iter()
            .any(|(id, a, _)| *id == session && a.key == asset.key)
        {
            return Ok(());
        }
        if self.assets.len() >= 128
            || self
                .assets
                .iter()
                .map(|(_, a, _)| a.rgba.len())
                .sum::<usize>()
                + asset.rgba.len()
                > 512 * 1024 * 1024
        {
            return Err("Pending image asset budget exceeded".into());
        }
        self.assets.push_back((session, asset, 0));
        Ok(())
    }
    /// Whether the client has the whole scene of `session` at `generation`
    /// or later.
    pub fn delivered(&self, session: u64, generation: u64) -> bool {
        self.cursors.get(&session).is_some_and(|c| c.generation >= generation)
    }
    pub fn forget(&mut self, session: u64) {
        self.cursors.remove(&session);
    }
    pub fn terminal(&mut self, session: &mut Session) -> Result<Option<Vec<u8>>, Error> {
        let cursor = self.cursors.entry(session.id).or_default();
        // Pending::base records the cursor revision when this transaction began.
        let initial = cursor.pending.as_ref().map_or(cursor.revision == 0, |p| p.base == 0);
        let small_only = !self.flow.bulk_available(initial);
        if small_only && self.flow.small_credit() == 0 { return Ok(None); }
        if small_only && cursor.pending.is_some() { return Ok(None); }
        // During a synchronized-output block (DEC mode 2026) the client gets
        // the scene from just before it; the block arrives whole once it ends.
        let (target, generation) = session.sync_hold()
            .map_or((session.revision, session.scene_generation), |h| (h.revision, h.generation));
        // Finish deltas and usable snapshots. Once quiet, replace a partial
        // copy that would already need another snapshot at commit.
        if cursor.pending.as_ref().is_some_and(|p| p.snapshot && p.offset < p.bytes.len() / 2 && p.revision != target
            && (p.generation != generation || session.presentation_chunks.front()
                .is_some_and(|(r, _)| p.revision + 1 < *r)))
            && session.sync_hold().is_none() && session.scene_ready()
            && session.last_published.elapsed() >= QUIET
        {
            cursor.pending = None;
        }
        if session.publication_deadline().is_some() && cursor.pending.is_none() {
            return Ok(None);
        }
        if cursor.pending.is_none()
            && (cursor.revision != target || cursor.generation != generation)
        {
            let behind = session
                .presentation_chunks
                .front()
                .is_some_and(|(r, _)| cursor.revision + 1 < *r);
            if behind && small_only { return Ok(None); }
            if behind && cursor.generation == generation && cursor.revision != 0
                && cursor.defer_snapshot(session, Instant::now())
            {
                return Ok(None);
            }
            let delta_bytes = session.presentation_chunks.iter()
                .filter(|(r, _)| *r > cursor.revision && *r <= target)
                .map(|(_, bytes)| bytes.len()).sum();
            let snapshot = cursor.revision == 0
                || cursor.generation != generation
                || behind
                // A large redraw can be cheaper to replace. Scrolling
                // through long history usually costs less as a delta.
                || checkpoint_backlog(delta_bytes, session);
            if small_only && (snapshot || delta_bytes > self.flow.small_credit()) {
                return Ok(None);
            }
            // A checkpoint cannot serialize an unfinished control string. Live
            // projected text can still flow while an image is being received.
            // A held scene has a snapshot only after a resize; others wait.
            if snapshot && session.sync_hold().map_or(!session.scene_ready(), |h| h.snapshot.is_none()) {
                return Ok(None);
            }
            if snapshot { cursor.snapshot_started = Some(Instant::now()); }
            let mut bytes = match session.sync_hold() {
                Some(h) if snapshot => h.snapshot.clone().unwrap(),
                None if snapshot => session.scene_checkpoint()?,
                _ => Arc::new(
                    session
                        .presentation_chunks
                        .iter()
                        .filter(|(r, _)| *r > cursor.revision && *r <= target)
                        .flat_map(|(_, bytes)| bytes.iter().copied())
                        .collect(),
                ),
            };
            let graphics = match session.sync_hold() {
                Some(h) => h.graphics.clone().unwrap_or_else(|| cursor.graphics.clone()),
                None => session.scene_graphics()?,
            };
            let metadata = if snapshot || cursor.graphics != graphics {
                serde_json::to_vec(&graphics)?
            } else {
                Vec::new()
            };
            let graphics_bytes = metadata.len();
            if !metadata.is_empty() {
                Arc::make_mut(&mut bytes).extend_from_slice(&metadata);
            }
            cursor.pending = Some(Pending {
                bytes,
                offset: 0,
                revision: target,
                base: cursor.revision,
                generation,
                snapshot,
                graphics,
                columns: session.columns,
                rows: session.rows,
                exited: session.exited,
                limits: session.limits,
                graphics_bytes,
            });
        }
        let Some(pending) = cursor.pending.as_mut() else {
            return Ok(None);
        };
        // Placement metadata counts against the same window as the text.
        if small_only && pending.bytes.len() > self.flow.small_credit() { return Ok(None); }
        let end = if small_only { pending.bytes.len() } else {
            (pending.offset + self.flow.chunk(initial)).min(pending.bytes.len())
        };
        let commit = end == pending.bytes.len();
        let transaction = Transaction {
            revision: pending.revision,
            base: pending.base,
            snapshot: pending.snapshot,
            replace: pending.snapshot,
            offset: pending.offset,
            total: pending.bytes.len(),
            commit,
            graphics_bytes: pending.graphics_bytes,
        };
        let mut header = json!({"type":"terminal", "scene":transaction, "session":session.id,
            "columns":pending.columns,"rows":pending.rows,"exited":pending.exited,"limits":pending.limits});
        self.flow.tag(&mut header, end - pending.offset, initial);
        self.last_terminal = Some(session.id);
        let out = packet(&header, &pending.bytes[pending.offset..end]);
        pending.offset = end;
        if commit {
            if let Some(start) = cursor.snapshot_started.take() {
                let now = Instant::now();
                cursor.transfer_time = now.duration_since(start);
                cursor.last_snapshot = Some(now);
            }
            cursor.revision = pending.revision;
            cursor.generation = pending.generation;
            cursor.graphics = pending.graphics.clone();
            cursor.pending = None;
        }
        Ok(Some(out))
    }
    pub fn asset(
        &mut self,
        sessions: &mut std::collections::BTreeMap<u64, Session>,
        local: bool,
    ) -> Option<Vec<u8>> {
        if !self.flow.bulk_available(false) { return None; }
        let (session, asset, offset) = self.assets.front_mut()?;
        #[cfg(target_os = "macos")]
        if *offset == 0 {
            if let Some(channel) = self.gpu.as_ref().filter(|c| c.active()) {
                let next = self.sequence + 1;
                match sessions
                    .get_mut(session)
                    .ok_or_else(|| "Session closed".to_string())
                    .and_then(|s| s.shared_image(asset))
                    .and_then(|surface| channel.send(&surface, next))
                {
                    Ok(false) => return None,
                    Ok(true) => {
                        self.sequence = next;
                        let header = json!({"type":"terminal_asset_gpu","session":session,"asset":asset.key,"sequence":next,"width":asset.width,"height":asset.height});
                        self.assets.pop_front();
                        return Some(packet(&header, &[]));
                    }
                    Err(_) => self.gpu = None,
                }
            }
        }
        // The owner has already decoded the upload. Direct IPC consumers use
        // those pixels, including reconnects; only network delivery trades
        // client decoding for the smaller retained compressed payload.
        let (format, bytes) = if local {
            ("rgba", asset.rgba.as_ref())
        } else {
            asset.png.as_ref().map_or(("rgba", asset.rgba.as_ref()), |png| ("png", png.as_ref()))
        };
        let end = (*offset + self.flow.chunk(false)).min(bytes.len());
        let chunk = AssetChunk {
            asset: asset.key.clone(),
            width: asset.width,
            height: asset.height,
            format: format.into(),
            offset: *offset,
            total: bytes.len(),
        };
        let mut header = json!({"type":"terminal_asset","session":session,"asset":chunk});
        self.flow.tag(&mut header, end - *offset, false);
        let out = packet(
            &header,
            &bytes[*offset..end],
        );
        *offset = end;
        if end == bytes.len() {
            self.assets.pop_front();
        }
        Some(out)
    }
}

#[cfg(target_os = "macos")]
pub fn gpu_command(c: &mut Client, value: &serde_json::Value) -> Result<(), Error> {
    let result = (|| -> Result<bool, Error> {
        match value["type"].as_str() {
            Some("terminal_gpu_offer") => {
                let crate::connection::Connection::Local(peer) = &c.socket else {
                    return Err("Native resources require a direct local connection".into());
                };
                let pid = peer.local_peer_pid().ok_or("Cannot verify socket peer")?;
                if value["mechanism"] != "mach-iosurface-v1" {
                    return Err("Unsupported resource mechanism".into());
                }
                c.scenes.gpu = Some(graffitty_chromium_video::shared_gpu::Channel::new(
                    value["endpoint"].as_str().ok_or("Missing GPU endpoint")?,
                    pid,
                )?);
                Ok(false)
            }
            Some("terminal_gpu_confirm") => Ok(c
                .scenes
                .gpu
                .as_mut()
                .ok_or("No resource probe")?
                .confirm()?),
            _ => {
                c.scenes.gpu = None;
                Ok(false)
            }
        }
    })();
    crate::send(
        c,
        match result {
            Ok(active) => {
                json!({"type":"ack","request":value["request"],"result":{"active":active}})
            }
            Err(error) => {
                json!({"type":"error","request":value["request"],"message":error.to_string()})
            }
        },
    )
}

pub fn send_updates(c: &mut Client, session: &mut Session) -> Result<(), Error> {
    if let Some(bytes) = c.scenes.terminal(session)? {
        queue(c, Message::Binary(bytes.into()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_backlogs_stay_incremental_and_large_backlogs_checkpoint() {
        let mut scene = Scene::new();
        assert!(!checkpoint_backlog(0, &scene.session));
        assert!(!checkpoint_backlog(1024, &scene.session));
        assert!(!checkpoint_backlog(CHUNK, &scene.session));
        assert!(checkpoint_backlog(CHUNK + 1, &scene.session));
        // Never serialize a partial OSC/APC/control string as a snapshot.
        scene.write(b"\x1b]0;unfinished");
        assert!(!checkpoint_backlog(CHUNK * 100, &scene.session));
    }

    #[test]
    fn credits_bound_outstanding_packets_and_reject_future_acknowledgements() {
        let mut flow = Flow { enabled: true, ..Default::default() };
        let mut header = json!({});
        flow.tag(&mut header, CHUNK, false);
        flow.tag(&mut header, CHUNK, false);
        assert!(!flow.available(false));
        flow.acknowledge(3);
        assert!(!flow.available(false));
        flow.acknowledge(1);
        assert!(flow.available(false));
        assert_eq!(flow.outstanding.len(), 1);
        flow.acknowledge(1);
        assert_eq!(flow.outstanding.len(), 1);
        flow.acknowledge(2);
        assert!(flow.outstanding.is_empty());
        assert_eq!(flow.bytes, 0);
    }

    #[test]
    fn small_pane_updates_share_byte_credit_but_packet_count_stays_bounded() {
        let mut flow = Flow { enabled: true, ..Default::default() };
        let mut header = json!({});
        for _ in 0..8 {
            assert!(flow.available(false));
            flow.tag(&mut header, 100, false);
        }
        assert!(!flow.available(false));
        assert_eq!(flow.bytes, 800);
        flow.acknowledge(9);
        assert!(!flow.available(false), "Future acknowledgments cannot release credit");
        flow.acknowledge(2);
        assert_eq!(flow.bytes, 600);
        assert!(flow.available(false));
        flow.tag(&mut header, CHUNK, false);
        assert!(!flow.available(false), "A full chunk exhausts the remaining byte budget");
        assert!(flow.bytes <= CHUNK * 2);
    }

    /// One owner, one client cursor, output in exactly the chunks sent.
    struct Scene {
        session: Session,
        output: std::sync::mpsc::SyncSender<Vec<u8>>,
        replication: Replication,
    }
    impl Scene {
        fn new() -> Self {
            let shell = if cfg!(windows) { "cmd.exe" } else { "/bin/sh" };
            let mut session = Session::new(1, 1, "sync-output", shell, "private", "capability",
                "graffitty", None, None).unwrap();
            let output = session.scripted_output();
            let mut scene = Scene { session, output, replication: Replication::default() };
            assert!(scene.frames()[0].0["scene"]["snapshot"].as_bool().unwrap());
            scene
        }
        fn write(&mut self, bytes: &[u8]) {
            self.output.send(bytes.to_vec()).unwrap();
            self.session.poll();
        }
        /// Every committed transaction the client receives now: header, payload.
        fn frames(&mut self) -> Vec<(serde_json::Value, Vec<u8>)> {
            let mut frames: Vec<(serde_json::Value, Vec<u8>)> = Vec::new();
            let mut open = false;
            while let Some(packet) = self.replication.terminal(&mut self.session).unwrap() {
                assert_eq!(&packet[..4], b"GRT2");
                let length = u32::from_le_bytes(packet[4..8].try_into().unwrap()) as usize;
                let header: serde_json::Value = serde_json::from_slice(&packet[8..8 + length]).unwrap();
                let payload = &packet[8 + length..];
                if open { frames.last_mut().unwrap().1.extend_from_slice(payload); }
                else { frames.push((header.clone(), payload.to_vec())); }
                open = !header["scene"]["commit"].as_bool().unwrap();
            }
            assert!(!open, "A transaction stopped half sent");
            frames
        }
        fn text(&mut self) -> String {
            let frames = self.frames();
            assert_eq!(frames.len(), 1, "Expected exactly one frame");
            String::from_utf8_lossy(&frames[0].1).into_owned()
        }
    }

    #[test]
    fn subscription_keeps_live_cursors_and_snapshots_returning_panes() {
        let mut scene = Scene::new();
        let id = scene.session.id;
        scene.replication.subscribe(&[id, id + 1]);
        assert!(scene.frames().is_empty(), "A retained pane already has its snapshot");

        scene.write(b"x");
        scene.replication.subscribe(&[id]);
        let frames = scene.frames();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].0["scene"]["snapshot"], false);

        scene.replication.subscribe(&[]);
        scene.replication.subscribe(&[id]);
        assert_eq!(scene.frames()[0].0["scene"]["snapshot"], true);
    }

    #[test]
    fn an_echo_can_pass_two_bulk_packets_without_exceeding_credit() {
        let mut scene = Scene::new();
        scene.replication.enable_flow(false);
        let flow = &mut scene.replication.flow;
        for _ in 0..2 {
            flow.tag(&mut json!({}), flow.chunk(false), false);
        }
        assert!(!flow.available(false));
        assert_eq!(flow.small_credit(), SMALL_UPDATE);
        scene.write(b"x");
        assert_eq!(scene.text(), "x");
        assert_eq!(scene.replication.flow.bytes, 2 * CHUNK - SMALL_UPDATE + 1);

        scene.replication.forget(scene.session.id);
        assert!(scene.frames().is_empty(), "A snapshot cannot use the echo reserve");
        scene.replication.acknowledge(1);
        assert_eq!(scene.frames()[0].0["scene"]["snapshot"], true);
    }

    #[test]
    fn a_lagging_pane_waits_for_quiet_or_its_capture_budget() {
        let mut scene = Scene::new();
        let id = scene.session.id;
        scene.write(b"lost");
        scene.write(b"more");
        scene.session.presentation_chunks.pop_front();
        let now = Instant::now();
        scene.replication.cursors.get_mut(&id).unwrap().last_snapshot = Some(now);
        assert!(scene.frames().is_empty());
        scene.write(b"still printing");
        let cursor = scene.replication.cursors.get_mut(&id).unwrap();
        scene.session.last_published = now + Duration::from_millis(990);
        assert!(cursor.defer_snapshot(&scene.session, now + Duration::from_millis(999)));
        assert!(!cursor.defer_snapshot(&scene.session, now + Duration::from_secs(1)));
        scene.session.scene_capture_time = Duration::from_millis(120);
        scene.session.last_published = now + Duration::from_millis(2390);
        assert!(cursor.defer_snapshot(&scene.session, now + Duration::from_millis(2399)));
        assert!(!cursor.defer_snapshot(&scene.session, now + Duration::from_millis(2400)));
        assert!(!cursor.defer_snapshot(&scene.session, now + Duration::from_millis(2440)));
        scene.session.last_published = now - Duration::from_millis(50);
        assert_eq!(scene.frames()[0].0["scene"]["snapshot"], true);
    }

    #[test]
    fn a_busy_pane_yields_then_publishes_all_queued_output() {
        use std::time::{Duration, Instant};
        let mut scene = Scene::new();
        let start = Instant::now();
        for _ in 0..8 { scene.output.send(vec![b'x'; CHUNK]).unwrap(); }
        scene.output.send(b"tail".to_vec()).unwrap();
        scene.session.poll_at(start);
        assert!(!scene.session.text(false).unwrap().contains("tail"));
        scene.session.poll_at(start + Duration::from_millis(1));
        scene.session.poll_at(start + Duration::from_millis(4));
        assert!(scene.text().ends_with("tail"));
    }

    #[test]
    fn short_bulk_packets_leave_slots_for_sibling_echoes() {
        let mut scene = Scene::new();
        scene.replication.enable_flow(false);
        for _ in 0..6 { scene.replication.flow.tag(&mut json!({}), 8192, false); }
        assert!(!scene.replication.flow.bulk_available(false));
        for _ in 0..2 {
            scene.write(b"x");
            assert_eq!(scene.text(), "x");
        }
        scene.write(b"y");
        assert!(scene.frames().is_empty());
        scene.replication.acknowledge(8);
        assert_eq!(scene.text(), "y");
    }

    #[test]
    fn quiet_replaces_a_partial_snapshot_overtaken_by_the_ring() {
        let mut scene = Scene::new();
        scene.write(&b"line\r\n".repeat(32000));
        scene.replication.forget(scene.session.id);
        let packet = scene.replication.terminal(&mut scene.session).unwrap().unwrap();
        assert!(packet.len() > CHUNK);
        for _ in 0..4097 { scene.write(b"x\r"); }
        scene.write(b"last");
        scene.session.last_published -= QUIET;
        let frames = scene.frames();
        assert_eq!(frames.len(), 1);
        let (header, bytes) = &frames[0];
        let tx: Transaction = serde_json::from_value(header["scene"].clone()).unwrap();
        assert!(tx.snapshot && tx.replace);
        assert_eq!(tx.offset, 0);
        assert_eq!(tx.revision, scene.session.revision);
        assert_eq!(&bytes[..tx.total - tx.graphics_bytes], scene.session.scene_checkpoint().unwrap().as_slice());
    }

    #[test]
    fn local_first_copy_can_continue_after_a_replacement_hits_its_limit() {
        let mut echo = Scene::new();
        let mut bulk = Scene::new();
        bulk.session.id = 2;
        let mut initial = Scene::new();
        initial.session.id = 3;
        let replication = &mut echo.replication;
        replication.terminal(&mut bulk.session).unwrap().unwrap();
        replication.enable_flow(true);
        let block = b"0123456789012345678901234567890123456789\r\n".repeat(1500);
        for _ in 0..36 {
            bulk.write(&block);
            initial.write(&block);
        }
        bulk.session.poll_at(Instant::now() + QUIET);
        initial.session.poll_at(Instant::now() + QUIET);
        bulk.session.last_published -= QUIET;
        initial.session.last_published -= QUIET;
        assert!(bulk.session.presentation_chunks[0].0 > replication.cursors[&2].revision + 1);
        while replication.terminal(&mut bulk.session).unwrap().is_some() {}
        assert_eq!(replication.flow.bytes, 512 * 1024 - SMALL_UPDATE);
        assert!(replication.cursors[&2].pending.as_ref().unwrap().snapshot);
        assert!(!replication.pending());
        echo.write(b"x");
        assert_eq!(echo.text(), "x");
        assert!(echo.replication.terminal(&mut initial.session).unwrap().is_some());
        assert!(echo.replication.pending());
        while echo.replication.terminal(&mut initial.session).unwrap().is_some() {}
        // The first echo used one of the 32 slots, leaving 31 bulk packets.
        assert_eq!(echo.replication.flow.outstanding.len(), 32);
        assert!(echo.replication.flow.bytes > 30 * CHUNK);
        assert!(echo.replication.terminal(&mut bulk.session).unwrap().is_none());
        echo.write(b"y");
        assert_eq!(echo.text(), "y");
        assert!(echo.replication.flow.bytes <= 2 * 1024 * 1024);
    }

    #[test]
    fn first_copy_reserves_echo_credit_even_at_the_local_limit() {
        let mut flow = Flow { enabled: true, local: true, ..Default::default() };
        for _ in 0..32 {
            assert!(flow.bulk_available(true));
            flow.tag(&mut json!({}), flow.chunk(true), true);
        }
        assert!(!flow.bulk_available(true));
        assert_eq!(flow.small_credit(), SMALL_UPDATE);
        flow.tag(&mut json!({}), SMALL_UPDATE, false);
        assert_eq!(flow.bytes, 2 * 1024 * 1024);
        assert_eq!(flow.small_credit(), 0);
        flow.bytes += 1;
        assert_eq!(flow.small_credit(), 0);
    }

    #[test]
    fn one_mib_of_output_stays_a_delta_with_long_history() {
        let mut scene = Scene::new();
        scene.write(&b"line\r\n".repeat(32000));
        scene.frames();
        assert!(scene.session.scene_cells() > 2 * 1024 * 1024);
        for _ in 0..32 {
            scene.write(&[b'x'; 32 * 1024]);
        }
        let frames = scene.frames();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].0["scene"]["snapshot"], false);
        assert_eq!(frames[0].1.len(), 1024 * 1024);
    }

    #[test]
    fn scrolling_delta_finishes_even_when_more_output_arrives() {
        let mut scene = Scene::new();
        let lines = b"line\r\n".repeat(12000);
        scene.write(&lines);
        let first = scene.replication.terminal(&mut scene.session).unwrap().unwrap();
        assert!(first.ends_with(&lines[..CHUNK]));
        scene.write(b"next");
        let rest = scene.frames();
        assert_eq!(rest.len(), 2);
        assert_eq!(rest[0].0["scene"]["snapshot"], false);
        assert_eq!(rest[0].0["scene"]["offset"], CHUNK);
        assert_eq!(rest[0].1, &lines[CHUNK..]);
        assert_eq!(rest[1].0["scene"]["base"], rest[0].0["scene"]["revision"]);
        assert_eq!(rest[1].1, b"next");
    }

    // The terminal engine checks every page in a debug build, which takes this
    // test over 25 minutes. Run it with `cargo test --profile e2e`.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "too slow in a debug build: use --profile e2e")]
    fn random_output_and_delayed_credit_converge_to_the_owner() {
        use graffitty_terminal_core::{checkpoint::capture_frontend, new_vt};
        use std::time::{Duration, Instant};
        for seed in 1..=16u64 {
            let mut scene = Scene::new();
            scene.replication = Replication::default();
            let flow = seed % 2 == 0;
            if flow { scene.replication.enable_flow(false); }
            let mut random = seed;
            let mut next = || {
                random ^= random << 13;
                random ^= random >> 7;
                random ^= random << 17;
                random
            };
            let mut replica = None;
            let mut revision = 0;
            let mut bytes = Vec::new();
            let mut ack = 0;
            let mut pump = |scene: &mut Scene| {
                let packet = scene.replication.terminal(&mut scene.session).unwrap()?;
                let len = u32::from_le_bytes(packet[4..8].try_into().unwrap()) as usize;
                let header: serde_json::Value = serde_json::from_slice(&packet[8..8 + len]).unwrap();
                let tx: Transaction = serde_json::from_value(header["scene"].clone()).unwrap();
                if tx.offset == 0 && tx.snapshot && tx.replace { bytes.clear(); }
                assert_eq!(tx.offset, bytes.len());
                bytes.extend_from_slice(&packet[8 + len..]);
                if tx.commit {
                    assert_eq!(tx.total, bytes.len());
                    if tx.snapshot {
                        replica = Some(new_vt(
                            header["columns"].as_u64().unwrap() as u16,
                            header["rows"].as_u64().unwrap() as u16,
                            scene.session.limits.scrollback_bytes as usize,
                        ).unwrap());
                    } else {
                        assert_eq!(tx.base, revision);
                    }
                    replica.as_mut().unwrap().vt_write(&bytes[..tx.total - tx.graphics_bytes]);
                    bytes.clear();
                    revision = tx.revision;
                }
                Some(if flow { header["flow"].as_u64().unwrap() } else { 0 })
            };
            for _ in 0..128 {
                match next() % 12 {
                    0 => scene.session.resize(40 + (next() % 48) as u16, 12 + (next() % 10) as u16).unwrap(),
                    1 => scene.write(b"\x1b[2J\x1b[H"),
                    2 => scene.write(b"\x1b[?1049h\x1b[Halt\x1b[?1049l"),
                    // Span packets without overflowing the byte budget after a resize.
                    3 => scene.write(format!("{:036}\r\n", next()).repeat(1800).as_bytes()),
                    4 => scene.write(b"\x1b[?2026hblock\x1b[?2026l"),
                    _ => scene.write(format!("{}\r\n", next()).as_bytes()),
                }
                if let Some(sequence) = pump(&mut scene) {
                    ack = sequence;
                }
                // Some acknowledgements never arrive. Later cumulative ones
                // release their credit, even if stale ones follow them.
                match next() % 5 {
                    0 => scene.replication.acknowledge(ack),
                    1 => scene.replication.acknowledge(ack.saturating_sub(3)),
                    _ => {}
                }
            }
            scene.session.poll_at(Instant::now() + Duration::from_millis(5));
            scene.session.last_published -= Duration::from_millis(50);
            scene.replication.acknowledge(ack);
            while let Some(sequence) = pump(&mut scene) {
                scene.replication.acknowledge(sequence);
            }
            // Evict a revision after a fresh snapshot, then keep writing.
            // The quiet recovery must reproduce all the randomized history.
            if seed % 4 < 2 {
                scene.replication.forget(scene.session.id);
                while let Some(sequence) = pump(&mut scene) {
                    scene.replication.acknowledge(sequence);
                }
                for _ in 0..4097 {
                    scene.write(b"x\r");
                }
                let cursor = scene.replication.cursors.get_mut(&scene.session.id).unwrap();
                assert!(scene.session.presentation_chunks[0].0 > cursor.revision + 1);
                cursor.last_snapshot = Some(Instant::now());
                assert!(pump(&mut scene).is_none());
                scene.write(b"last");
                assert!(pump(&mut scene).is_none());
                scene.session.last_published -= Duration::from_millis(50);
            }
            while let Some(sequence) = pump(&mut scene) {
                scene.replication.acknowledge(sequence);
            }
            assert!(bytes.is_empty());
            assert_eq!(revision, scene.session.revision);
            let actual = capture_frontend(replica.as_mut().unwrap()).unwrap();
            let expected = scene.session.scene_checkpoint().unwrap();
            assert!(actual == *expected, "Different screen or history for seed {seed}");
        }
    }

    #[test]
    fn interactive_output_is_immediate_even_after_resize() {
        let mut scene = Scene::new();
        scene.session.resize(52, 12).unwrap();
        assert_eq!(scene.frames()[0].0["columns"], 52);
        for bytes in [b"x".as_slice(), b"prompt> "] {
            scene.write(bytes);
            assert!(scene.text().contains(std::str::from_utf8(bytes).unwrap()));
        }
    }

    #[test]
    fn a_split_resize_repaint_never_exposes_just_the_earlier_lines() {
        use std::time::{Duration, Instant};
        for another_step in [false, true] {
            let mut scene = Scene::new();
            scene.write(b"earlier> echo ok\r\nok\r\nlast> ");
            scene.frames();
            scene.session.resize(52, 12).unwrap();
            scene.frames();
            let start = Instant::now();
            scene.output.send(b"\r\x1b[J".to_vec()).unwrap();
            scene.session.poll_at(start);
            if another_step { scene.session.resize(51, 12).unwrap(); }
            assert!(scene.frames().is_empty());
            scene.output.send(b"last> ".to_vec()).unwrap();
            scene.session.poll_at(start + Duration::from_micros(400));
            scene.session.poll_at(start + Duration::from_millis(2));
            let text = scene.text();
            assert!(text.contains("last>"), "{text:?}");
        }
    }

    #[test]
    fn a_real_clear_is_visible_after_one_quiet_millisecond() {
        use std::time::{Duration, Instant};
        let mut scene = Scene::new();
        scene.session.resize(52, 12).unwrap();
        scene.frames();
        let start = Instant::now();
        scene.output.send(b"\x1b[2J".to_vec()).unwrap();
        scene.session.poll_at(start);
        assert!(scene.frames().is_empty());
        scene.session.poll_at(start + Duration::from_millis(1));
        assert!(scene.text().contains("\x1b[2J"));
        scene.output.send(b"\x1b[2J".to_vec()).unwrap();
        scene.session.poll_at(start + Duration::from_secs(1));
        assert!(scene.text().contains("\x1b[2J"));
    }

    #[test]
    fn bulk_output_waits_for_one_quiet_millisecond_or_three_total() {
        use std::time::{Duration, Instant};
        for writes in [1, 12] {
            let mut scene = Scene::new();
            let start = Instant::now();
            for n in 0..writes {
                scene.output.send(vec![b'a'; 1024]).unwrap();
                scene.session.poll_at(start + Duration::from_micros(n * 250));
                assert!(scene.frames().is_empty());
            }
            scene.session.poll_at(start + Duration::from_millis(if writes == 1 { 1 } else { 3 }));
            assert_eq!(scene.frames().len(), 1);
        }
    }

    #[test]
    fn large_output_and_resize_release_the_publication_window() {
        let mut scene = Scene::new();
        scene.output.send(vec![b'a'; CHUNK]).unwrap();
        scene.session.poll();
        assert!(scene.session.publication_deadline().is_none());
        scene.output.send(vec![b'b'; 1024]).unwrap();
        scene.session.poll();
        assert!(scene.session.publication_deadline().is_some());
        scene.session.resize(48, 12).unwrap();
        assert!(scene.session.publication_deadline().is_none());
        assert!(!scene.frames().is_empty());
    }

    #[test]
    fn synchronized_output_reaches_clients_as_one_finished_frame() {
        let mut scene = Scene::new();
        scene.write(b"OLD_FRAME");
        assert!(scene.text().contains("OLD_FRAME"));
        // Bytes before the block in the same chunk are not held.
        scene.write(b"BEFORE\x1b[?2026h\x1b[2J\x1b[HHALF");
        let before = scene.text();
        assert!(before.contains("BEFORE") && !before.contains("\x1b[2J") && !before.contains("HALF"), "{before:?}");
        scene.write(b"_DRAWN");
        assert!(scene.frames().is_empty(), "No frame while the block is open");
        scene.write(b" FINAL\x1b[?2026l");
        let finished = scene.text();
        assert!(finished.contains("\x1b[2J\x1b[HHALF") && finished.contains("_DRAWN FINAL"), "{finished:?}");
        assert!(scene.frames().is_empty());
        // The owner VT never waits: text reads see the live screen.
        assert!(scene.session.text(false).unwrap().contains("HALF_DRAWN FINAL"));
    }

    #[test]
    fn a_block_that_ends_and_restarts_in_one_chunk_shows_its_finished_frame() {
        let mut scene = Scene::new();
        scene.write(b"\x1b[?2026h\x1b[2JFIRST\x1b[?2026l\x1b[?2026h\x1b[2JSECOND");
        let text = scene.text();
        assert!(text.contains("FIRST") && !text.contains("SECOND"), "{text:?}");
        scene.write(b"\x1b[?2026l");
        assert!(scene.text().contains("SECOND"));
    }

    #[test]
    fn a_block_that_never_ends_shows_after_the_timeout() {
        let mut scene = Scene::new();
        scene.write(b"\x1b[?2026h\x1b[2JSTUCK");
        assert!(scene.frames().is_empty());
        std::thread::sleep(crate::session::SYNC_TIMEOUT + std::time::Duration::from_millis(50));
        scene.session.poll();
        let text = scene.text();
        // Replicas leave the mode with the owner.
        assert!(text.contains("STUCK") && text.ends_with("\x1b[?2026l"), "{text:?}");
        assert!(scene.session.sync_hold().is_none());
        // Output after the timeout flows until the program starts another block.
        scene.write(b"LATER");
        assert!(scene.text().contains("LATER"));
        scene.write(b"\x1b[?2026h\x1b[2JNEXT");
        assert!(scene.frames().is_empty());
    }

    #[test]
    fn resize_ends_a_block_and_its_scene_reaches_the_client() {
        let mut scene = Scene::new();
        scene.write(b"\x1b[?2026h\x1b[2JHALF");
        assert!(scene.frames().is_empty());
        scene.session.resize(40, 10).unwrap();
        let generation = scene.session.scene_generation;
        assert!(!scene.replication.delivered(1, generation));
        let frames = scene.frames();
        assert_eq!(frames.len(), 1);
        assert!(frames[0].0["scene"]["snapshot"].as_bool().unwrap());
        assert_eq!(frames[0].0["columns"], 40);
        assert!(scene.replication.delivered(1, generation), "layout_applied can follow");
    }

    #[test]
    fn a_block_started_after_a_resize_still_delivers_the_reflowed_scene() {
        let mut scene = Scene::new();
        scene.write(b"REFLOWED");
        scene.frames();
        scene.session.resize(40, 10).unwrap();
        let generation = scene.session.scene_generation;
        // The program's SIGWINCH redraw starts before this client is served.
        scene.write(b"\x1b[?2026h\x1b[2JREDRAW");
        let frames = scene.frames();
        assert_eq!(frames.len(), 1);
        let text = String::from_utf8_lossy(&frames[0].1);
        assert!(frames[0].0["scene"]["snapshot"].as_bool().unwrap());
        assert!(text.contains("REFLOWED") && !text.contains("REDRAW"), "{text:?}");
        assert!(scene.replication.delivered(1, generation), "layout_applied is not held");
        scene.write(b"\x1b[?2026l");
        assert!(scene.text().contains("REDRAW"));
    }

    #[test]
    fn a_new_client_during_a_block_never_sees_it_half_drawn() {
        let mut scene = Scene::new();
        scene.write(b"SETTLED");
        scene.frames();
        // The first block at this scene generation keeps a snapshot of the
        // frame before it, so a client that joins now starts from that.
        scene.write(b"\x1b[?2026h\x1b[2JHALF");
        let mut early = Replication::default();
        let packet = early.terminal(&mut scene.session).unwrap().unwrap();
        let text = String::from_utf8_lossy(&packet);
        assert!(text.contains("SETTLED") && !text.contains("HALF"), "{text:?}");
        scene.write(b"\x1b[?2026l");
        // Later blocks keep no snapshot: a client that joins waits for the end.
        scene.write(b"\x1b[?2026h\x1b[2JAGAIN");
        let mut late = Replication::default();
        assert!(late.terminal(&mut scene.session).unwrap().is_none());
        scene.write(b"\x1b[?2026l");
        let packet = late.terminal(&mut scene.session).unwrap().unwrap();
        assert!(String::from_utf8_lossy(&packet).contains("AGAIN"));
    }

}

pub fn requested_key(value: &serde_json::Value) -> Result<AssetKey, Error> {
    let key: AssetKey = serde_json::from_value(value["asset"].clone())?;
    if key.0.len() != 64 || !key.0.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Invalid image asset key".into());
    }
    Ok(key)
}
