//! Shared transaction assembly and background preparation for all frontends.
//! A partial snapshot never mutates the visible VT. Heavy snapshot parsing and
//! image decoding run on the receiver thread; adapters receive owned results.
use crate::mirror::Update;
use anyhow::{Result, ensure};
use graffitty_protocol::terminal_scene::{AssetChunk, AssetKey, Graphics, Transaction};
use graffitty_terminal_core::vt::{Terminal};
use std::{collections::BTreeMap, sync::Arc};

/// A default-allocated terminal with no callbacks, borrowed references,
/// custom allocator, or image decoder state. Its exclusive ownership can
/// cross a thread boundary. Once adopted, adapters get the ordinary !Send
/// Terminal.
///
/// Never add an API here accepting callbacks or exposing a borrowed Terminal.
pub struct PreparedTerminal(Terminal<'static, 'static>);
// Ghostty's VT has no thread affinity. The Rust wrapper is !Send because it
// permits arbitrary allocators/callbacks; this constructor permits neither.
unsafe impl Send for PreparedTerminal {}
impl PreparedTerminal {
    fn new(update: &Update) -> Result<Self> {
        let limits = update.limits;
        limits.validate().map_err(anyhow::Error::msg)?;
        let mut vt = graffitty_terminal_core::new_vt(update.columns, update.rows, limits.scrollback_bytes as usize)?;
        vt.set_kitty_image_storage_limit(0)?;
        vt.set_kitty_image_from_file_allowed(false)?;
        vt.set_kitty_image_temp_file_dir(None)?;
        vt.set_kitty_image_from_shared_mem_allowed(false)?;
        Ok(Self(vt))
    }
    pub fn adopt(self) -> Terminal<'static, 'static> {
        self.0
    }
}

pub struct Commit {
    pub update: Update,
    pub revision: u64,
    /// Total text and metadata payload bytes in this committed transaction.
    pub payload_bytes: usize,
    pub graphics: Option<Graphics>,
    pub terminal: Option<PreparedTerminal>,
    pub text: Vec<u8>,
}
impl Commit {
    /// Bytes charged when a frozen viewer retains this commit. Snapshot text
    /// has already expanded into VT pages and is absent from the text buffer.
    pub fn held_bytes(&self) -> usize {
        use graffitty_protocol::terminal_scene::{Image, Placement};

        let mut bytes = self.text.capacity();
        if let Some(terminal) = &self.terminal {
            let resident = terminal.0.memory_usage().map(|usage| {
                let pages = usage.primary_resident_bytes.saturating_add(usage.alternate_resident_bytes);
                usize::try_from(pages).unwrap_or(usize::MAX)
            }).unwrap_or(self.payload_bytes);
            bytes = bytes.saturating_add(resident.max(1 << 20));
        }
        if let Some(graphics) = &self.graphics {
            bytes = bytes.saturating_add(graphics.images.capacity() * size_of::<Image>());
            bytes = bytes.saturating_add(graphics.placements.capacity() * size_of::<Placement>());
            for image in &graphics.images {
                bytes = bytes.saturating_add(image.asset.0.capacity());
            }
        }
        bytes
    }

    /// Batch adjacent writes for one terminal. Preserve the entire VT stream
    /// so cursor motion, progress reports and split escape sequences survive.
    pub(crate) fn fold_delta(&mut self, newer: &mut Self) -> bool {
        if newer.terminal.is_some() || newer.update.reset
            || self.update.columns != newer.update.columns
            || self.update.rows != newer.update.rows
            || self.update.limits != newer.update.limits
        { return false; }
        // Bound the work of one UI apply even when output never stops.
        if self.text.len().saturating_add(newer.text.len()) > 64 * 1024 {
            return false;
        }
        self.text.append(&mut newer.text);
        self.update = newer.update.clone();
        self.revision = newer.revision;
        self.payload_bytes = self.payload_bytes.saturating_add(newer.payload_bytes);
        if newer.graphics.is_some() { self.graphics = newer.graphics.take(); }
        true
    }
}

struct Pending {
    revision: u64,
    base: u64,
    total: usize,
    offset: usize,
    update: Update,
    terminal: Option<PreparedTerminal>,
    text: Vec<u8>,
    graphics_bytes: usize,
    metadata: Vec<u8>,
}
#[derive(Default)]
pub struct Replica {
    revision: u64,
    pending: Option<Pending>,
}
impl Replica {
    pub fn push(
        &mut self,
        update: Update,
        transaction: Transaction,
        bytes: &[u8],
    ) -> Result<Option<Commit>> {
        ensure!(
            (1..=500).contains(&update.columns) && (1..=300).contains(&update.rows),
            "Invalid terminal dimensions"
        );
        ensure!(
            transaction.total <= 256 * 1024 * 1024,
            "Terminal snapshot exceeds budget"
        );
        ensure!(
            transaction.graphics_bytes <= transaction.total
                && transaction.graphics_bytes <= 16 * 1024 * 1024,
            "Placement metadata exceeds budget"
        );
        if transaction.offset == 0 {
            ensure!(
                self.pending.is_none() || (transaction.snapshot && transaction.replace),
                "Snapshot replaced without explicit resync"
            );
            ensure!(
                transaction.snapshot || transaction.base == self.revision,
                "Terminal revision gap"
            );
            self.pending = Some(Pending {
                revision: transaction.revision,
                base: transaction.base,
                total: transaction.total,
                offset: 0,
                terminal: if transaction.snapshot {
                    Some(PreparedTerminal::new(&update)?)
                } else {
                    None
                },
                update,
                text: Vec::new(),
                graphics_bytes: transaction.graphics_bytes,
                metadata: Vec::new(),
            });
        }
        let pending = self
            .pending
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("Missing terminal snapshot start"))?;
        ensure!(
            pending.revision == transaction.revision
                && pending.base == transaction.base
                && pending.total == transaction.total
                && pending.graphics_bytes == transaction.graphics_bytes
                && pending.offset == transaction.offset
                && pending.offset + bytes.len() <= pending.total,
            "Invalid terminal transaction sequence"
        );
        let text_len = (pending.total - pending.graphics_bytes)
            .saturating_sub(pending.offset)
            .min(bytes.len());
        if let Some(terminal) = &mut pending.terminal {
            terminal.0.vt_write(&bytes[..text_len]);
        } else {
            pending.text.extend_from_slice(&bytes[..text_len]);
        }
        pending.metadata.extend_from_slice(&bytes[text_len..]);
        pending.offset += bytes.len();
        if !transaction.commit {
            return Ok(None);
        }
        ensure!(pending.offset == pending.total, "Premature terminal commit");
        let pending = self.pending.take().unwrap();
        self.revision = pending.revision;
        let graphics = if pending.metadata.is_empty() {
            None
        } else {
            Some(serde_json::from_slice(&pending.metadata)?)
        };
        Ok(Some(Commit {
            update: pending.update,
            revision: pending.revision,
            payload_bytes: pending.total,
            graphics,
            terminal: pending.terminal,
            text: pending.text,
        }))
    }
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

#[derive(Clone)]
pub struct Pixels {
    pub key: AssetKey,
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<[u8]>,
}
struct PendingAsset {
    first: AssetChunk,
    data: Vec<u8>,
    last_chunk: std::time::Instant,
}

#[derive(Default)]
pub struct Assets {
    pending: BTreeMap<(graffitty_protocol::SessionId, AssetKey), PendingAsset>,
}
impl Assets {
    pub(crate) fn retain_sessions(&mut self, live: &std::collections::BTreeSet<graffitty_protocol::SessionId>) {
        self.pending.retain(|(id, _), _| live.contains(id));
    }

    pub fn push_for(&mut self, session: graffitty_protocol::SessionId, chunk: AssetChunk, bytes: &[u8]) -> Result<Option<Pixels>> {
        let key = (session, chunk.asset.clone());
        let result = self.push_chunk(&key, chunk, bytes);
        if result.is_err() { self.pending.remove(&key); }
        result
    }

    pub fn push(&mut self, chunk: AssetChunk, bytes: &[u8]) -> Result<Option<Pixels>> {
        self.push_for(graffitty_protocol::SessionId(0), chunk, bytes)
    }

    fn push_chunk(&mut self, key: &(graffitty_protocol::SessionId, AssetKey), chunk: AssetChunk, bytes: &[u8]) -> Result<Option<Pixels>> {
        ensure!(
            chunk.width > 0
                && chunk.height > 0
                && chunk.width <= 8192
                && chunk.height <= 8192
                && u64::from(chunk.width) * u64::from(chunk.height) <= 64 * 1024 * 1024
                && chunk.total <= 256 * 1024 * 1024,
            "Image exceeds budget"
        );
        ensure!(
            !bytes.is_empty() && chunk.offset <= chunk.total && bytes.len() <= chunk.total - chunk.offset,
            "Invalid image transfer sequence"
        );
        match chunk.format.as_str() {
            "png" => {}
            "rgba" => ensure!(chunk.total == chunk.width as usize * chunk.height as usize * 4, "Invalid RGBA image size"),
            _ => anyhow::bail!("Invalid image resource encoding"),
        }
        if chunk.offset == 0 {
            let now = std::time::Instant::now();
            self.pending.retain(|_, asset| now.duration_since(asset.last_chunk) < std::time::Duration::from_secs(60));
            // A complete packet leaves no pending transfer after this call.
            if bytes.len() < chunk.total && self.pending.len() >= 32 && !self.pending.contains_key(key)
                && let Some(oldest) = self.pending.iter().min_by_key(|(_, v)| v.last_chunk).map(|(k, _)| k.clone()) {
                self.pending.remove(&oldest);
            }
            self.pending
                .insert(key.clone(), PendingAsset { first: chunk.clone(), data: Vec::new(), last_chunk: now });
        } else {
            let asset = self.pending.get(key).ok_or_else(|| anyhow::anyhow!("Missing image transfer start"))?;
            ensure!(
                asset.data.len() == chunk.offset
                    && asset.first.total == chunk.total
                    && asset.first.width == chunk.width
                    && asset.first.height == chunk.height
                    && asset.first.format == chunk.format,
                "Invalid image transfer sequence"
            );
        }
        let mut used = self.pending.values().map(|asset| asset.data.len()).sum::<usize>();
        while used.saturating_add(bytes.len()) > 320_000_000 {
            let oldest = self.pending.iter().filter(|(k, _)| *k != key)
                .min_by_key(|(_, v)| v.last_chunk).map(|(k, _)| k.clone())
                .ok_or_else(|| anyhow::anyhow!("Pending image byte budget exceeded"))?;
            used -= self.pending.remove(&oldest).unwrap().data.len();
        }
        let PendingAsset { data, last_chunk, .. } = self.pending.get_mut(key).expect("validated transfer");
        *last_chunk = std::time::Instant::now();
        data.extend_from_slice(bytes);
        if data.len() != chunk.total {
            return Ok(None);
        }
        let data = self.pending.remove(key).unwrap().data;
        let rgba = graffitty_terminal_core::scene::decode_asset(&chunk, data)
            .map_err(|e| anyhow::anyhow!(e.to_string()))?;
        Ok(Some(Pixels {
            key: chunk.asset,
            width: chunk.width,
            height: chunk.height,
            rgba,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn held_delta_counts_allocated_graphics_without_a_terminal() {
        use graffitty_protocol::terminal_scene::{Image, Placement};
        let graphics = Graphics {
            images: vec![Image { id: 1, asset: AssetKey("a".repeat(64)), width: 1, height: 1 }],
            placements: Vec::with_capacity(256),
        };
        let expected = graphics.images.capacity() * size_of::<Image>()
            + graphics.images[0].asset.0.capacity()
            + graphics.placements.capacity() * size_of::<Placement>();
        let commit = Commit {
            update: update(), revision: 1, payload_bytes: 0, graphics: Some(graphics),
            terminal: None, text: Vec::new(),
        };
        assert_eq!(commit.held_bytes(), expected);
    }

    #[test]
    fn invalid_or_complete_image_start_preserves_other_partial_transfers() {
        let mut assets = Assets::default();
        let start = AssetChunk {
            asset: AssetKey("shared-image".into()), width: 1, height: 1,
            format: "rgba".into(), offset: 0, total: 4,
        };
        for id in 1..=32 {
            assert!(assets.push_for(graffitty_protocol::SessionId(id), start.clone(), &[1]).unwrap().is_none());
        }
        assert!(assets.push_for(graffitty_protocol::SessionId(33), start.clone(), &[0; 5]).is_err());
        // BLAKE3 of the two little-endian dimensions followed by these four RGBA bytes.
        let complete = AssetChunk {
            asset: AssetKey("f694916bf20bf44f294deb3629559f4ce8c8bceaf9b2c7597e1850e8b645cc56".into()),
            ..start.clone()
        };
        let pixels = assets.push_for(graffitty_protocol::SessionId(34), complete, &[1, 2, 3, 4]).unwrap().unwrap();
        assert_eq!(&*pixels.rgba, &[1, 2, 3, 4]);
        for id in 1..=32 {
            let next = AssetChunk { offset: 1, ..start.clone() };
            assert!(assets.push_for(graffitty_protocol::SessionId(id), next, &[2]).unwrap().is_none());
        }
    }

    fn update() -> Update {
        Update {
            columns: 20,
            rows: 5,
            reset: false,
            exited: false,
            limits: Default::default(),
        }
    }
    fn tx(
        revision: u64,
        base: u64,
        snapshot: bool,
        offset: usize,
        total: usize,
        commit: bool,
    ) -> Transaction {
        Transaction {
            revision,
            base,
            snapshot,
            replace: false,
            offset,
            total,
            commit,
            graphics_bytes: 0,
        }
    }
    #[test]
    fn progress_deltas_batch_after_the_snapshot_was_consumed() {
        let mut replica = Replica::default();
        let mut view = crate::mirror::Mirror::new(20, 5, (10, 20), Default::default()).unwrap();
        let initial = replica.push(update(), tx(1, 0, true, 0, 1, true), b"x").unwrap().unwrap();
        view.apply_scene(initial).unwrap();
        let mut pending: Option<Commit> = None;
        for rev in 2..=1001 {
            let text = format!("\rprogress {:04}", rev - 1);
            let mut next = replica.push(update(), tx(rev, rev - 1, false, 0, text.len(), true),
                text.as_bytes()).unwrap().unwrap();
            if let Some(old) = pending.as_mut() {
                assert!(old.fold_delta(&mut next));
            } else {
                pending = Some(next);
            }
        }
        let mut batch = pending.unwrap();
        assert_eq!(batch.revision, 1001);
        assert_eq!(batch.text.len(), 14_000);
        let mut next = replica.push(update(), tx(1002, 1001, false, 0, 1, true), b"!").unwrap().unwrap();
        next.update.columns += 1;
        assert!(!batch.fold_delta(&mut next));
        next.update.columns -= 1;
        next.text.resize(64 * 1024, b'x');
        assert!(!batch.fold_delta(&mut next));
        view.apply_scene(batch).unwrap();
        assert!(view.text(false).unwrap().starts_with("progress 1000"));
    }

    #[test]
    fn peer_output_preserves_the_reading_row_and_follows_at_bottom() {
        let mut view = crate::mirror::Mirror::new(20, 5, (10, 20), Default::default()).unwrap();
        let mut replica = Replica::default();
        let lines = (1..=20).map(|n| format!("{n}\r\n")).collect::<String>();
        let snapshot = replica.push(update(), tx(1, 0, true, 0, lines.len(), true), lines.as_bytes())
            .unwrap().unwrap();
        view.apply_scene(snapshot).unwrap();
        view.scroll = 7.5;
        let delta = |rev| tx(rev, rev - 1, false, 0, 4, true);
        let data = b"21\r\n";
        let commit = replica.push(update(), delta(2), data).unwrap().unwrap();
        view.apply_scene(commit).unwrap();
        assert_eq!(view.scroll, 8.5);

        view.scroll = 0.;
        let commit = replica.push(update(), delta(3), b"22\r\n").unwrap().unwrap();
        view.apply_scene(commit).unwrap();
        assert_eq!(view.scroll, 0.);
    }

    #[test]
    fn snapshot_discards_partial_progress_and_control_strings() {
        use graffitty_terminal_core::terminal_protocol::Event;

        let prefixes: &[(&[u8], &[u8], Event)] = &[
            (b"\x1b_Gi=42", b";AAAA\x1b\\", Event::KittyHeader("i=42".into())),
            (b"\x1bP+q", b"544e\x1b\\", Event::Capabilities("544e".into())),
            (b"\x1b]22;", b"pointer\x07", Event::Pointer("pointer".into())),
        ];
        for (prefix, tail, expected) in prefixes {
            let mut view = crate::mirror::Mirror::new(20, 5, (10, 20), Default::default()).unwrap();
            view.apply(&update(), prefix).unwrap();
            let snapshot = Replica::default().push(update(), tx(1, 0, true, 0, 1, true), b"x")
                .unwrap().unwrap();
            view.apply_scene(snapshot).unwrap();
            let mut events = Vec::new();
            view.images.feed_with_events(&mut view.vt, tail, |_, event| events.push(event.clone()));
            assert!(events.is_empty(), "Snapshot retained an unfinished message: {events:?}");
            view.images.feed_with_events(&mut view.vt, prefix, |_, event| events.push(event.clone()));
            view.images.feed_with_events(&mut view.vt, tail, |_, event| events.push(event.clone()));
            assert_eq!(events.as_slice(), std::slice::from_ref(expected));
        }

        let mut view = crate::mirror::Mirror::new(20, 5, (10, 20), Default::default()).unwrap();
        view.apply(&update(), b"\x1b]9;4;1;42\x07\x1b]9;4;1;").unwrap();
        assert_eq!(view.progress.value, 42);
        let snapshot = Replica::default().push(update(), tx(1, 0, true, 0, 1, true), b"x")
            .unwrap().unwrap();
        view.apply_scene(snapshot).unwrap();
        view.apply(&update(), b"75\x07").unwrap();
        assert_eq!((view.progress.state, view.progress.value), (0, -1));
        view.apply(&update(), b"\x1b]9;4;1;75\x07").unwrap();
        assert_eq!((view.progress.state, view.progress.value), (1, 75));
    }

    #[test]
    fn snapshot_discards_unfinished_multipart_image() {
        let mut view = crate::mirror::Mirror::new(20, 5, (10, 20), Default::default()).unwrap();
        let header = b"\x1b]1337;MultipartFile=inline=1\x07";
        let pixels = b"\x1b]1337;FilePart=iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==\x07";
        let end = b"\x1b]1337;FileEnd\x07";
        view.apply(&update(), header).unwrap();
        view.apply(&update(), pixels).unwrap();
        let snapshot = Replica::default().push(update(), tx(1, 0, true, 0, 1, true), b"x")
            .unwrap().unwrap();
        view.apply_scene(snapshot).unwrap();
        // Replicas normally receive server pixels. Enable local storage to observe
        // whether the inline decoder places an image when FileEnd arrives.
        view.vt.set_kitty_image_storage_limit(1024 * 1024).unwrap();
        view.apply(&update(), end).unwrap();
        let placements = |view: &crate::mirror::Mirror| {
            graffitty_terminal_core::image_render::placements(&view.vt, (10., 20.)).unwrap()
        };
        assert!(placements(&view).is_empty());
        for packet in [header.as_slice(), pixels.as_slice(), end.as_slice()] {
            view.apply(&update(), packet).unwrap();
        }
        assert_eq!(placements(&view).len(), 1);
    }

    #[test]
    fn partial_snapshot_keeps_visible_terminal_until_atomic_adoption() {
        let mut view = crate::mirror::Mirror::new(20, 5, (10, 20), Default::default()).unwrap();
        view.apply(&update(), b"OLD_VISIBLE").unwrap();
        let mut replica = Replica::default();
        assert!(
            replica
                .push(update(), tx(9, 0, true, 0, 13, false), b"\x1bcNEW")
                .unwrap()
                .is_none()
        );
        assert!(view.text(false).unwrap().contains("OLD_VISIBLE"));
        let commit = replica
            .push(update(), tx(9, 0, true, 5, 13, true), b"_VISIBLE")
            .unwrap()
            .unwrap();
        view.apply_scene(commit).unwrap();
        let text = view.text(false).unwrap();
        assert!(text.contains("NEW_VISIBLE") && !text.contains("OLD_VISIBLE"));
        let commit = replica
            .push(update(), tx(10, 9, false, 0, 1, true), b"!")
            .unwrap()
            .unwrap();
        view.apply_scene(commit).unwrap();
        assert!(view.text(false).unwrap().contains("NEW_VISIBLE!"));
    }
    #[test]
    fn revision_gaps_and_replaced_or_truncated_snapshots_are_rejected() {
        let mut replica = Replica::default();
        assert!(
            replica
                .push(update(), tx(4, 3, false, 0, 1, true), b"x")
                .is_err()
        );
        replica.reset();
        replica
            .push(update(), tx(4, 0, true, 0, 10, false), b"first")
            .unwrap();
        assert!(
            replica
                .push(update(), tx(5, 0, true, 0, 5, true), b"later")
                .is_err()
        );
        assert!(
            replica
                .push(update(), tx(4, 0, true, 5, 10, true), b"bad")
                .is_err()
        );
    }
    #[test]
    fn prepared_snapshot_can_cross_worker_boundary_without_callbacks() {
        let commit = std::thread::spawn(|| {
            Replica::default()
                .push(update(), tx(1, 0, true, 0, 4, true), b"TEXT")
                .unwrap()
                .unwrap()
        })
        .join()
        .unwrap();
        let mut view = crate::mirror::Mirror::new(20, 5, (10, 20), Default::default()).unwrap();
        view.apply_scene(commit).unwrap();
        assert!(view.text(false).unwrap().contains("TEXT"));
    }
    #[test]
    fn large_graphics_metadata_is_chunked_separately_from_text() {
        let mut replica = Replica::default();
        let graphics = Graphics {
            images: (1..2000)
                .map(|id| graffitty_protocol::terminal_scene::Image {
                    id,
                    asset: AssetKey("a".repeat(64)),
                    width: 1,
                    height: 1,
                })
                .collect(),
            placements: vec![],
        };
        let metadata = serde_json::to_vec(&graphics).unwrap();
        assert!(metadata.len() > graffitty_protocol::MAX_HEADER);
        let mut bytes = b"TEXT".to_vec();
        bytes.extend(&metadata);
        let mut committed = None;
        for (i, part) in bytes.chunks(16384).enumerate() {
            let offset = i * 16384;
            let mut transaction = tx(
                1,
                0,
                true,
                offset,
                bytes.len(),
                offset + part.len() == bytes.len(),
            );
            transaction.graphics_bytes = metadata.len();
            committed = replica.push(update(), transaction, part).unwrap();
        }
        let commit = committed.unwrap();
        assert_eq!(commit.graphics.as_ref().unwrap().images.len(), 1999);
        let mut view = crate::mirror::Mirror::new(20, 5, (10, 20), Default::default()).unwrap();
        view.apply_scene(commit).unwrap();
        assert_eq!(view.text(false).unwrap().trim(), "TEXT");
    }
    #[test]
    fn explicit_resync_replaces_only_staging_not_visible_state() {
        let mut replica = Replica::default();
        replica
            .push(update(), tx(1, 0, true, 0, 100, false), b"STALE")
            .unwrap();
        let mut replacement = tx(2, 0, true, 0, 5, true);
        replacement.replace = true;
        let commit = replica
            .push(update(), replacement, b"FRESH")
            .unwrap()
            .unwrap();
        let mut view = crate::mirror::Mirror::new(20, 5, (10, 20), Default::default()).unwrap();
        view.apply_scene(commit).unwrap();
        assert_eq!(view.text(false).unwrap().trim(), "FRESH");
    }

    #[test]
    fn scene_graphics_survive_reconnect_discard_and_delete_by_original_id() {
        use graffitty_protocol::{
            SessionId,
            terminal_scene::{Image, Placement},
        };

        let asset = AssetKey("f694916bf20bf44f294deb3629559f4ce8c8bceaf9b2c7597e1850e8b645cc56".into());
        let with_image = Graphics {
            images: vec![Image { id: 9002, asset: asset.clone(), width: 1, height: 1 }],
            placements: vec![Placement {
                image: 9002,
                id: 1,
                z: 0,
                virtual_: false,
                column: 0,
                row: 0,
                columns: 4,
                rows: 2,
                offset: [0, 0],
                source: [0, 0, 1, 1],
            }],
        };
        let pack = |replica: &mut Replica, rev: u64, base: u64, snapshot: bool, text: &[u8], graphics: &Graphics| {
            let meta = serde_json::to_vec(graphics).unwrap();
            let mut payload = text.to_vec();
            payload.extend_from_slice(&meta);
            let mut transaction = tx(rev, base, snapshot, 0, payload.len(), true);
            transaction.graphics_bytes = meta.len();
            replica.push(update(), transaction, &payload).unwrap().unwrap()
        };

        let mut replica = Replica::default();
        let initial = pack(&mut replica, 1, 0, true, b"IMG", &with_image);
        let mut view = crate::mirror::Mirror::new(20, 5, (10, 20), Default::default()).unwrap();
        view.apply_scene(initial).unwrap();
        // Client never opens server-side temp files directly; server resolves to assets.
        assert_ne!(view.vt.is_kitty_image_from_file_allowed().unwrap(), Some(true));
        assert_eq!(view.images.missing_assets(&view.vt), vec![asset.clone()]);

        let mut assets = Assets::default();
        let pixels = assets
            .push_for(
                SessionId(1),
                AssetChunk {
                    asset: asset.clone(),
                    width: 1,
                    height: 1,
                    format: "rgba".into(),
                    offset: 0,
                    total: 4,
                },
                &[1, 2, 3, 4],
            )
            .unwrap()
            .unwrap();
        view.images.receive_asset(pixels);
        assert!(view.images.missing_assets(&view.vt).is_empty());
        let visible = graffitty_terminal_core::image_render::scene_placements(
            &view.vt,
            view.images.scene.as_ref().unwrap(),
            (10., 20.),
        )
        .unwrap();
        assert!(visible.iter().any(|p| p.image_id == 9002));

        // Reconnect after discarding client state: reset clears cached scene/assets,
        // and the fresh snapshot restores image 9002.
        view.reset(20, 5, Default::default()).unwrap();
        assert!(view.images.scene.is_none());
        assert!(view.images.assets.is_empty());
        replica.reset();
        let restored = pack(&mut replica, 2, 0, true, b"IMG", &with_image);
        view.apply_scene(restored).unwrap();
        assert_eq!(view.images.missing_assets(&view.vt), vec![asset.clone()]);
        let visible = graffitty_terminal_core::image_render::scene_placements(
            &view.vt,
            view.images.scene.as_ref().unwrap(),
            (10., 20.),
        )
        .unwrap();
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].image_id, 9002);

        // The PNG transfer is separate from the reconnect snapshot's text.
        let mut png = Vec::new();
        image::ImageEncoder::write_image(
            image::codecs::png::PngEncoder::new(&mut png),
            &[1, 2, 3, 4], 1, 1, image::ExtendedColorType::Rgba8,
        ).unwrap();
        let chunk = AssetChunk {
            asset: asset.clone(), width: 1, height: 1, format: "png".into(),
            offset: 0, total: png.len(),
        };
        for attempt in 0..7 {
            if attempt != 0 {
                view.reset(20, 5, Default::default()).unwrap();
                replica.reset();
                view.apply_scene(pack(&mut replica, 2, 0, true, b"IMG", &with_image)).unwrap();
                assert_eq!(view.images.missing_assets(&view.vt), vec![asset.clone()]);
            }
            let offset = 8 + attempt;
            assert!(assets.push_for(SessionId(1), chunk.clone(), &png[..offset]).unwrap().is_none());
            assert!(view.images.assets.is_empty());
            let tail = AssetChunk { offset, ..chunk.clone() };
            let pixels = assets.push_for(SessionId(1), tail, &png[offset..]).unwrap().unwrap();
            assert_eq!(&*pixels.rgba, &[1, 2, 3, 4]);
            view.images.receive_asset(pixels);
            assert!(view.images.missing_assets(&view.vt).is_empty());
            let visible = graffitty_terminal_core::image_render::scene_placements(
                &view.vt, view.images.scene.as_ref().unwrap(), (10., 20.),
            ).unwrap();
            assert_eq!(visible.len(), 1);
            assert_eq!(visible[0].image_id, 9002);
        }

        // Deletion by original ID (a=d,d=I,i=9002) clears placement on the next scene delta.
        let cleared = pack(&mut replica, 3, 2, false, b"", &Graphics::default());
        view.apply_scene(cleared).unwrap();
        let visible = graffitty_terminal_core::image_render::scene_placements(
            &view.vt,
            view.images.scene.as_ref().unwrap(),
            (10., 20.),
        )
        .unwrap();
        assert!(visible.is_empty());
    }
}
