//! One subscription per launcher, shared across conversation switches.
use graffitty_graph_protocol::Client;
use std::{
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
        mpsc::{SyncSender, TrySendError},
    },
    thread,
    time::Duration,
};

const ONLINE: u8 = 1;
const CHANGED: u8 = 2;
const READY: u8 = 4;

#[derive(Default, Clone)]
pub(super) struct Watch(Arc<AtomicU8>);

impl Watch {
    pub(super) fn start(client: Client, wake: SyncSender<()>) -> Self {
        let watch = Self::default();
        let state = watch.clone();
        // If a thread cannot be allocated, stay offline and use the fallback.
        let _ = thread::Builder::new()
            .name("agy-graph-watch".into())
            .spawn(move || {
                let mut retry = 1;
                loop {
                    let mut first = true;
                    let result = client.watch_graph(|| {
                        let flags = if first { READY } else { 0 };
                        first = false;
                        state
                            .0
                            .fetch_or(ONLINE | CHANGED | flags, Ordering::Release);
                        !matches!(wake.try_send(()), Err(TrySendError::Disconnected(_)))
                    });
                    if result.is_ok() {
                        break;
                    }
                    state.0.store(0, Ordering::Release);
                    if matches!(wake.try_send(()), Err(TrySendError::Disconnected(_))) {
                        break;
                    }
                    if !first {
                        retry = 1;
                    }
                    thread::sleep(Duration::from_secs(retry));
                    retry = (retry * 2).min(10);
                }
            });
        watch
    }

    pub(super) fn take(&self) -> Change {
        let flags = self.0.fetch_and(ONLINE, Ordering::AcqRel);
        Change {
            online: flags & ONLINE != 0,
            changed: flags & CHANGED != 0,
            ready: flags & READY != 0,
        }
    }
}

pub(super) struct Change {
    pub online: bool,
    pub changed: bool,
    pub ready: bool,
}
