//! Bounded background preparation; no UI/framework objects cross this boundary.
use crate::{
    mirror::Update,
    scene::{Assets, Commit, Pixels, Replica},
};
use graffitty_protocol::{
    SessionId,
    terminal_scene::{AssetChunk, Transaction},
};
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc::{self, SyncSender, TrySendError},
    },
    time::Instant,
};

pub enum Job {
    #[cfg(test)]
    Panic,
    Retain(std::collections::BTreeSet<SessionId>),
    Terminal(SessionId, Update, Transaction, Vec<u8>, Instant),
    Asset(SessionId, AssetChunk, Vec<u8>),
}
pub enum Prepared {
    AssetError(SessionId, String),
    Terminal(SessionId, Commit, Instant),
    Asset(SessionId, Pixels),
    Error(SessionId, String),
}
// Queued and executing jobs both own their credit. Unwinding drops every
// outstanding token, including those still in the disconnected input queue.
struct Credit(Arc<AtomicUsize>);
impl Drop for Credit {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Release);
    }
}

pub struct Worker {
    input: SyncSender<(Job, Option<Credit>)>,
    pub output: crate::scene_mailbox::Receiver,
    pending: Option<Job>,
    pub(crate) in_flight: Arc<AtomicUsize>,
    pub(crate) ready: Arc<AtomicUsize>,
}
impl Default for Worker {
    fn default() -> Self {
        let (input, jobs) = mpsc::sync_channel(32);
        let in_flight = Arc::new(AtomicUsize::new(0));
        let ready = Arc::new(AtomicUsize::new(0));
        let (results, output) = crate::scene_mailbox::channel(ready.clone());
        std::thread::Builder::new()
            .name("terminal-replica".into())
            .spawn(move || {
                let mut replicas: BTreeMap<SessionId, Replica> = BTreeMap::new();
                let mut assets = Assets::default();
                while let Ok((job, _credit)) = jobs.recv() {
                    let next = match job {
                        #[cfg(test)]
                        Job::Panic => panic!("test worker exit"),
                        Job::Retain(live) => {
                            replicas.retain(|id, _| live.contains(id));
                            assets.retain_sessions(&live);
                            None
                        }
                        Job::Terminal(id, update, tx, bytes, received_at) => match replicas
                                .entry(id)
                                .or_default()
                                .push(update, tx, &bytes)
                                .map(|v| v.map(|v| Prepared::Terminal(id, v, received_at))) {
                            Ok(next) => next,
                            Err(error) => {
                                replicas.remove(&id);
                                Some(Prepared::Error(id, error.to_string()))
                            }
                        },
                        Job::Asset(id, chunk, bytes) => match assets.push_for(id, chunk, &bytes) {
                            Ok(next) => next.map(|v| Prepared::Asset(id, v)),
                            Err(error) => Some(Prepared::AssetError(id, error.to_string())),
                        },
                    };
                    if let Some(next) = next {
                        if results.send(next).is_err() {
                            break;
                        }
                    }
                }
            })
            .expect("Start terminal replica worker");
        Self {
            input,
            output,
            pending: None,
            in_flight,
            ready,
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepared_but_undelivered_result_holds_credit() {
        let mut worker = Worker::default();
        assert!(worker.submit(Job::Terminal(SessionId(1), Update {
            columns: 0, rows: 24, reset: false, exited: false, limits: Default::default(),
        }, Transaction {
            revision: 1, base: 0, snapshot: true, replace: true, offset: 0,
            total: 0, commit: true, graphics_bytes: 0,
        }, Vec::new(), Instant::now())));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while worker.in_flight.load(Ordering::Acquire) != 0 {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(!worker.idle(), "Preparation alone must not release credits");
        assert!(matches!(worker.output.try_recv(), Ok(Prepared::Error(_, _))));
        assert!(worker.idle());
    }

    #[test]
    fn queued_outputs_hold_idle_until_every_result_is_delivered() {
        let mut worker = Worker::default();
        let job = |id, byte: u8| {
            Job::Terminal(
                SessionId(id),
                Update { columns: 20, rows: 5, reset: false, exited: false, limits: Default::default() },
                Transaction {
                    revision: 1, base: 0, snapshot: true, replace: true, offset: 0,
                    total: 1, commit: true, graphics_bytes: 0,
                },
                vec![byte],
                Instant::now(),
            )
        };
        assert!(worker.submit(job(1, b'a')));
        assert!(worker.submit(job(2, b'b')));
        assert!(!worker.idle(), "Submitted work must hold idle before preparation and delivery finish");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while worker.in_flight.load(Ordering::Acquire) != 0 {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert_eq!(worker.ready.load(Ordering::Acquire), 2);
        assert!(!worker.idle(), "Two prepared outputs must keep worker busy");
        assert!(matches!(worker.output.try_recv(), Ok(Prepared::Terminal(SessionId(1), _, _))));
        assert!(!worker.idle(), "One undelivered output must still keep worker busy");
        assert!(matches!(worker.output.try_recv(), Ok(Prepared::Terminal(SessionId(2), _, _))));
        assert!(worker.idle(), "Worker becomes idle once all prepared results are delivered");
    }

    #[test]
    fn unprepared_in_flight_and_pending_backpressure_hold_idle() {
        let (input, jobs) = mpsc::sync_channel(1);
        let in_flight = Arc::new(AtomicUsize::new(0));
        let ready = Arc::new(AtomicUsize::new(0));
        let (results, output) = crate::scene_mailbox::channel(ready.clone());
        let mut worker = Worker {
            input,
            output,
            pending: None,
            in_flight,
            ready,
        };
        let job = |id, byte: u8| {
            Job::Terminal(
                SessionId(id),
                Update { columns: 20, rows: 5, reset: false, exited: false, limits: Default::default() },
                Transaction {
                    revision: 1, base: 0, snapshot: true, replace: true, offset: 0,
                    total: 1, commit: true, graphics_bytes: 0,
                },
                vec![byte],
                Instant::now(),
            )
        };

        assert!(worker.idle());
        assert!(worker.submit(job(1, b'a')));
        assert_eq!(worker.in_flight.load(Ordering::Acquire), 1);
        assert_eq!(worker.ready.load(Ordering::Acquire), 0);
        assert!(worker.pending.is_none());
        assert!(!worker.idle(), "Unprepared in-flight work alone must hold credit");

        assert!(!worker.submit(job(2, b'b')));
        assert!(worker.pending.is_some());
        assert_eq!(worker.in_flight.load(Ordering::Acquire), 1);
        assert!(!worker.flush(), "Full input queue must keep pending backpressure");
        assert!(worker.pending.is_some());
        assert_eq!(worker.in_flight.load(Ordering::Acquire), 1);
        assert!(!worker.idle());

        drop(jobs.recv().unwrap());
        assert_eq!(worker.in_flight.load(Ordering::Acquire), 0);
        assert_eq!(worker.ready.load(Ordering::Acquire), 0);
        assert!(worker.pending.is_some());
        assert!(!worker.idle(), "Pending backpressure alone must hold credit");

        assert!(worker.flush());
        assert!(worker.pending.is_none());
        assert_eq!(worker.in_flight.load(Ordering::Acquire), 1);
        assert_eq!(worker.ready.load(Ordering::Acquire), 0);
        assert!(!worker.idle(), "Flushed in-flight work must hold credit until finished");

        drop(jobs.recv().unwrap());
        assert_eq!(worker.in_flight.load(Ordering::Acquire), 0);
        assert_eq!(worker.ready.load(Ordering::Acquire), 0);
        assert!(worker.pending.is_none());
        assert!(worker.idle(), "Worker becomes idle once in-flight and pending work finish");
        drop(results);
    }
}

impl Worker {
    /// Credit is returned only after preparation AND UI delivery. A decoder
    /// with a full presentation mailbox is not idle, even if input is empty.
    pub fn idle(&self) -> bool {
        self.pending.is_none()
            && self.in_flight.load(Ordering::Acquire) == 0
            && self.ready.load(Ordering::Acquire) == 0
    }
    pub fn flush(&mut self) -> bool {
        let Some(job) = self.pending.take() else {
            return true;
        };
        self.submit(job)
    }
    pub fn submit(&mut self, job: Job) -> bool {
        assert!(
            self.pending.is_none(),
            "Flush backpressure before submitting another packet"
        );
        let credit = (!matches!(&job, Job::Retain(_))).then(|| {
            self.in_flight.fetch_add(1, Ordering::Release);
            Credit(self.in_flight.clone())
        });
        match self.input.try_send((job, credit)) {
            Ok(()) => true,
            Err(TrySendError::Full((job, _))) => {
                self.pending = Some(job);
                false
            }
            Err(TrySendError::Disconnected(_)) => false,
        }
    }
}
