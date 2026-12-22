//! Bounded presentation mailbox. Complete snapshots supersede unconsumed
//! terminal states; ordered assets/errors are never discarded as visual frames.
use crate::scene_worker::Prepared;
use std::{
    collections::VecDeque,
    sync::{Arc, Condvar, Mutex, atomic::{AtomicUsize, Ordering}, mpsc::TryRecvError},
};

const CAPACITY: usize = 32;
struct State {
    queue: VecDeque<Prepared>,
    closed: bool,
}
struct Shared {
    state: Mutex<State>,
    space: Condvar,
    ready: Arc<AtomicUsize>,
}
pub(crate) struct Sender(Arc<Shared>);
pub struct Receiver(Arc<Shared>);

pub(crate) fn channel(ready: Arc<AtomicUsize>) -> (Sender, Receiver) {
    let shared = Arc::new(Shared {
        state: Mutex::new(State { queue: VecDeque::new(), closed: false }),
        space: Condvar::new(),
        ready,
    });
    (Sender(shared.clone()), Receiver(shared))
}
impl Sender {
    pub(crate) fn send(&self, mut next: Prepared) -> Result<(), ()> {
        let mut state = self.0.state.lock().unwrap();
        if state.closed { return Err(()); }
        if let Prepared::Terminal(id, commit, received_at) = &mut next {
            if commit.terminal.is_none() {
                // Assets for this or other panes do not break VT ordering.
                // Errors do: the consumer must observe the resync boundary.
                for previous in state.queue.iter_mut().rev() {
                    match previous {
                        Prepared::Error(other, _) | Prepared::Asset(other, _) if other == id => break,
                        Prepared::Terminal(other, old, previous_time) if other == id => {
                            let has_output = !commit.text.is_empty();
                            if old.fold_delta(commit) {
                                if has_output { *previous_time = *received_at; }
                                return Ok(());
                            }
                            break;
                        }
                        _ => {}
                    }
                }
            }
            // An error is a resync boundary. Do not erase states on the other
            // side of it, even if the next snapshot has already arrived.
            if commit.terminal.is_some() {
                let boundary = state.queue.iter().rposition(|p| matches!(p, Prepared::Error(other, _) if other == id))
                    .map_or(0, |i| i + 1);
                let before = state.queue.len();
                let mut index = 0;
                state.queue.retain_mut(|p| {
                    let keep = if index >= boundary && let Prepared::Terminal(other, old, _) = p && other == id {
                        old.terminal = None;
                        !old.text.is_empty()
                    } else { true };
                    index += 1;
                    keep
                });
                self.0.ready.fetch_sub(before - state.queue.len(), Ordering::AcqRel);
            }
        }
        while state.queue.len() >= CAPACITY && !state.closed {
            state = self.0.space.wait(state).unwrap();
        }
        if state.closed { return Err(()); }
        state.queue.push_back(next);
        self.0.ready.fetch_add(1, Ordering::Release);
        Ok(())
    }
}
impl Drop for Sender {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        if !state.closed {
            state.closed = true;
            self.0.ready.fetch_add(1, Ordering::Release);
        }
    }
}
impl Receiver {
    pub fn try_recv(&self) -> Result<Prepared, TryRecvError> {
        // Never stall the render thread behind producer-side reclamation.
        let mut state = match self.0.state.try_lock() {
            Ok(state) => state,
            Err(std::sync::TryLockError::WouldBlock) => return Err(TryRecvError::Empty),
            Err(std::sync::TryLockError::Poisoned(error)) => error.into_inner(),
        };
        if let Some(next) = state.queue.pop_front() {
            self.0.ready.fetch_sub(1, Ordering::AcqRel);
            self.0.space.notify_one();
            Ok(next)
        } else if state.closed {
            self.0.ready.store(0, Ordering::Release);
            Err(TryRecvError::Disconnected)
        } else {
            Err(TryRecvError::Empty)
        }
    }
}
impl Drop for Receiver {
    fn drop(&mut self) {
        self.0.state.lock().unwrap_or_else(|e| e.into_inner()).closed = true;
        self.0.space.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{mirror::Update, scene::Replica};
    use graffitty_protocol::{SessionId, terminal_scene::Transaction};

    fn snapshot(id: u64, revision: u64) -> Prepared {
        let mut replica = Replica::default();
        let update = Update { columns: 80, rows: 24, reset: false, exited: false, limits: Default::default() };
        let tx = Transaction { revision, base: 0, snapshot: true, replace: true, offset: 0, total: 1, commit: true, graphics_bytes: 0 };
        Prepared::Terminal(SessionId(id), replica.push(update, tx, b"x").unwrap().unwrap(), std::time::Instant::now())
    }

    #[test]
    fn stalled_consumer_keeps_only_latest_snapshot_per_terminal() {
        let ready = Arc::new(AtomicUsize::new(0));
        let (sender, receiver) = channel(ready.clone());
        for revision in 1..=1000 {
            sender.send(snapshot(1, revision)).unwrap();
            sender.send(snapshot(2, revision)).unwrap();
        }
        assert_eq!(ready.load(Ordering::Acquire), 2);
        for id in [1, 2] {
            let Prepared::Terminal(session, commit, _) = receiver.try_recv().unwrap() else { panic!() };
            assert_eq!(session, SessionId(id));
            assert_eq!(commit.revision, 1000);
        }
        assert_eq!(ready.load(Ordering::Acquire), 0);
    }

    #[test]
    fn deltas_fold_into_pending_snapshot_without_an_extra_ui_commit() {
        let ready = Arc::new(AtomicUsize::new(0));
        let (sender, receiver) = channel(ready.clone());
        sender.send(snapshot(1, 1)).unwrap();
        let mut replica = Replica::default();
        let update = Update { columns: 80, rows: 24, reset: false, exited: false, limits: Default::default() };
        replica.push(update.clone(), Transaction { revision: 1, base: 0, snapshot: true, replace: true, offset: 0, total: 1, commit: true, graphics_bytes: 0 }, b"x").unwrap();
        for revision in 2..=100 {
            let commit = replica.push(update.clone(), Transaction {
                revision, base: revision - 1, snapshot: false, replace: false,
                offset: 0, total: 7, commit: true, graphics_bytes: 0,
            }, b"\x1b[Hdone").unwrap().unwrap();
            sender.send(Prepared::Terminal(SessionId(1), commit, std::time::Instant::now())).unwrap();
        }
        assert_eq!(ready.load(Ordering::Acquire), 1);
        let Prepared::Terminal(_, commit, _) = receiver.try_recv().unwrap() else { panic!() };
        assert_eq!(commit.revision, 100);
        assert_eq!(commit.text, b"\x1b[Hdone".repeat(99));
        let mut mirror = crate::mirror::Mirror::new(80, 24, (10, 22), Default::default()).unwrap();
        mirror.apply_scene(commit).unwrap();
        assert!(mirror.text(false).unwrap().starts_with("done"));
        assert_eq!(mirror.vt.cursor_x().unwrap(), 4);
    }

    #[test]
    fn folded_deltas_deliver_clipboard_pointer_progress_and_image_events() {
        use crate::effects::Event;
        use graffitty_terminal_core::{clipboard_core::{Action, Transfer}, vt::mouse::Shape};
        let ready = Arc::new(AtomicUsize::new(0));
        let (sender, receiver) = channel(ready.clone());
        let mut replica = Replica::default();
        let update = Update { columns: 80, rows: 24, reset: false, exited: false, limits: Default::default() };
        let packets: &[&[u8]] = &[
            b"x",
            b"\x1b]52;c;?\x07\x1b]52;c;b2s=\x07\x1b]5522;type=write\x1b\\",
            b"\x1b]5522;type=wdata:mime=aW1hZ2UvcG5n;AQID\x1b\\\x1b]5522;type=wdata\x1b\\",
            b"\x1b]22;poin",
            b"ter\x07\x1b]9;4;1;67\x07\x1b]1337;MultipartFile=inline=1\x07",
            b"\x1b]1337;FilePart=iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==\x07",
        ];
        for (i, bytes) in packets.iter().enumerate() {
            let tx = Transaction {
                revision: i as u64 + 1, base: i as u64, snapshot: i == 0, replace: false,
                offset: 0, total: bytes.len(), commit: true, graphics_bytes: 0,
            };
            let commit = replica.push(update.clone(), tx, bytes).unwrap().unwrap();
            sender.send(Prepared::Terminal(SessionId(1), commit, std::time::Instant::now())).unwrap();
        }
        assert_eq!(ready.load(Ordering::Acquire), 1);
        let Prepared::Terminal(_, commit, _) = receiver.try_recv().unwrap() else { panic!("expected a terminal snapshot") };
        let mut view = crate::mirror::Mirror::new(80, 24, (10, 22), Default::default()).unwrap();
        view.apply_scene(commit).unwrap();
        assert_eq!(view.vt.mouse_shape().unwrap(), Shape::Pointer);
        assert_eq!(view.events.pointer(&view.vt), "pointer");
        assert_eq!((view.progress.state, view.progress.value), (1, 67));

        let events = view.events.drain();
        assert!(matches!(events.first(), Some(Event::Read(b'c', true))));
        assert!(matches!(events.get(1), Some(Event::Write(text)) if text == "ok"));
        let mut transfer = Transfer::default();
        let mut writes = Vec::new();
        for event in events {
            if let Event::Rich(packet) = event {
                if let Action::Write { data, .. } = transfer.feed(&packet, true, true) {
                    writes.push(data);
                }
            }
        }
        assert_eq!(writes.len(), 1);
        assert_eq!(writes[0]["image/png"].as_slice(), &[1, 2, 3]);

        // Complete the folded transfer after enabling storage in the replica's test VT.
        view.vt.set_kitty_image_storage_limit(1024 * 1024).unwrap();
        view.apply(&update, b"\x1b]1337;FileEnd\x07").unwrap();
        assert_eq!(graffitty_terminal_core::image_render::placements(&view.vt, (10., 22.)).unwrap().len(), 1);
    }

    #[test]
    fn superseded_snapshots_keep_output_bytes_without_retaining_terminals() {
        let (sender, receiver) = channel(Default::default());
        for revision in 1..=12 {
            let mut frame = snapshot(1, revision);
            let Prepared::Terminal(_, commit, _) = &mut frame else { unreachable!() };
            commit.text.push(revision as u8);
            sender.send(frame).unwrap();
        }
        for revision in 1..=12 {
            let Prepared::Terminal(_, commit, _) = receiver.try_recv().unwrap() else { panic!() };
            assert_eq!(commit.text, [revision]);
            assert_eq!(commit.terminal.is_some(), revision == 12);
        }
    }

    #[test]
    fn error_boundaries_are_not_lost() {
        let (sender, receiver) = channel(Default::default());
        sender.send(snapshot(1, 1)).unwrap();
        sender.send(Prepared::Error(SessionId(1), "resync".into())).unwrap();
        sender.send(snapshot(1, 2)).unwrap();
        sender.send(snapshot(1, 3)).unwrap();
        assert!(matches!(receiver.try_recv(), Ok(Prepared::Terminal(_, c, _)) if c.revision == 1));
        assert!(matches!(receiver.try_recv(), Ok(Prepared::Error(_, _))));
        assert!(matches!(receiver.try_recv(), Ok(Prepared::Terminal(_, c, _)) if c.revision == 3));
    }

    #[test]
    fn snapshot_replacement_keeps_image_assets() {
        let (sender, receiver) = channel(Default::default());
        sender.send(snapshot(1, 1)).unwrap();
        sender.send(Prepared::Asset(SessionId(1), crate::scene::Pixels {
            key: graffitty_protocol::terminal_scene::AssetKey("a".repeat(64)),
            width: 1, height: 1, rgba: vec![1, 2, 3, 255].into(),
        })).unwrap();
        sender.send(snapshot(1, 2)).unwrap();
        assert!(matches!(receiver.try_recv(), Ok(Prepared::Asset(_, _))));
        assert!(matches!(receiver.try_recv(), Ok(Prepared::Terminal(_, c, _)) if c.revision == 2));
    }

    #[test]
    fn dropping_receiver_unblocks_a_full_producer() {
        let (sender, receiver) = channel(Default::default());
        for _ in 0..CAPACITY { sender.send(Prepared::Error(SessionId(1), "test".into())).unwrap(); }
        let thread = std::thread::spawn(move || sender.send(Prepared::Error(SessionId(1), "test".into())));
        drop(receiver);
        assert!(thread.join().unwrap().is_err());
    }
}
