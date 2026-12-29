//! Window wakeups carry no UI objects or terminal state across threads.
use std::sync::{Arc, Weak, atomic::{AtomicBool, AtomicUsize, AtomicU64, Ordering}};
use std::time::{Duration, Instant};

pub struct Wakeup {
    #[cfg(unix)]
    pub(crate) listeners: std::sync::Mutex<Vec<Weak<Interrupt>>>,
    pub(crate) transport: crate::transport::Readiness,
    pub(crate) pending: Arc<AtomicBool>,
    pub(crate) controller_pending: Arc<AtomicBool>,
    pub(crate) preparing: Arc<AtomicUsize>,
    pub(crate) prepared: Arc<AtomicUsize>,
    pub(crate) revision: Arc<AtomicU64>,
    /// Extra readiness sources outside the socket (chromium GPU mailboxes).
    pub(crate) probes: std::sync::Mutex<Vec<Arc<dyn Fn() -> bool + Send + Sync>>>,
}
#[cfg(unix)]
pub(crate) struct Interrupt(std::os::unix::net::UnixStream);
#[cfg(unix)]
impl Interrupt {
    fn signal(&self) {
        use std::io::Write;
        // A full socket already has a wake pending.
        let _ = (&self.0).write(&[1]);
    }
}
impl Wakeup {
    pub(crate) fn notify(&self) {
        #[cfg(unix)]
        if matches!(self.transport, crate::transport::Readiness::Local(_)) {
            self.listeners.lock().unwrap().retain(|listener| {
                let Some(interrupt) = listener.upgrade() else { return false };
                interrupt.signal();
                true
            });
        }
    }

    pub fn is_ready(&self) -> bool {
        self.pending.load(Ordering::Acquire)
            || self.controller_pending.load(Ordering::Acquire)
            || self.preparing.load(Ordering::Acquire) != 0
            || self.prepared.load(Ordering::Acquire) != 0
            || self.transport.is_ready()
            || self.probes.lock().is_ok_and(|probes| probes.iter().any(|probe| probe()))
    }
    /// Wake windows when `probe` reports work; probing must not consume it.
    pub fn add_probe(&self, probe: Arc<dyn Fn() -> bool + Send + Sync>) {
        if let Ok(mut probes) = self.probes.lock() { probes.push(probe); }
        self.notify();
    }
    /// Coalesce a burst into one event. The UI rearms after draining its frame;
    /// readiness is level-triggered, so arrivals during that frame cannot vanish.
    pub fn subscribe(self: &Arc<Self>, wake: impl Fn() + Send + 'static) -> std::io::Result<Subscription> {
        let source = Arc::downgrade(self);
        let control = Arc::new(Control::default());
        control.revision.store(self.revision.load(Ordering::Acquire), Ordering::Release);
        #[cfg(unix)]
        let local = if let crate::transport::Readiness::Local(socket) = &self.transport {
            use std::os::fd::AsFd;
            let (reader, writer) = std::os::unix::net::UnixStream::pair()?;
            reader.set_nonblocking(true)?;
            writer.set_nonblocking(true)?;
            let interrupt = Arc::new(Interrupt(writer));
            self.listeners.lock().unwrap().push(Arc::downgrade(&interrupt));
            Some((socket.as_fd().try_clone_to_owned()?, reader, interrupt))
        } else { None };
        #[cfg(unix)]
        let interrupt = local.as_ref().map(|(_, _, w)| w.clone());
        let state = control.clone();
        let watched = source.clone();
        std::thread::Builder::new().name("window-wakeup".into()).spawn(move || {
            while !state.stop.load(Ordering::Acquire) {
                let Some(source) = watched.upgrade() else { break };
                let current = source.revision.load(Ordering::Acquire);
                if !state.notified.load(Ordering::Acquire)
                    && Instant::now() >= *state.not_before.lock().unwrap()
                    && (source.is_ready() || state.revision.load(Ordering::Acquire) != current)
                    && !state.notified.swap(true, Ordering::AcqRel) { state.revision.store(current, Ordering::Release); wake(); }
                // The local socket and client notifications
                // can wake us directly. Keep the short poll for shared GPU probes,
                // remote UDP/controller mailboxes and in-flight scene preparation.
                #[cfg(unix)]
                if let Some((socket, reader, _)) = &local
                    && !state.notified.load(Ordering::Acquire)
                    && state.revision.load(Ordering::Acquire) == current
                    && source.probes.lock().unwrap().is_empty()
                    && !source.is_ready()
                {
                    use std::{io::Read, os::fd::AsRawFd};
                    drop(source);
                    let mut fds = [socket.as_raw_fd(), reader.as_raw_fd()].map(|fd|
                        libc::pollfd { fd, events: libc::POLLIN, revents: 0 });
                    // Both descriptors are owned for the entire wait. Bound the
                    // fallback for a newly added probe or a dropped client.
                    unsafe { libc::poll(fds.as_mut_ptr(), 2, 100) };
                    if fds[1].revents != 0 {
                        let _ = (&*reader).read(&mut [0; 256]);
                    }
                    continue;
                }
                drop(source);
                std::thread::sleep(Duration::from_millis(8));
            }
        })?;
        Ok(Subscription { source, control, #[cfg(unix)] interrupt })
    }
}
struct Control { revision: AtomicU64, stop: AtomicBool, notified: AtomicBool, not_before: std::sync::Mutex<Instant> }
impl Default for Control {
    fn default() -> Self { Self { revision: AtomicU64::new(0), stop: AtomicBool::new(false), notified: AtomicBool::new(false),
        not_before: std::sync::Mutex::new(Instant::now()) } }
}
pub struct Subscription { #[cfg(unix)] interrupt: Option<Arc<Interrupt>>, source: Weak<Wakeup>, control: Arc<Control> }
impl Subscription {
    pub fn matches(&self, source: &Arc<Wakeup>) -> bool {
        self.source.ptr_eq(&Arc::downgrade(source))
    }
    pub fn rearm(&self) { self.rearm_after(Duration::ZERO); }
    pub fn rearm_after(&self, delay: Duration) {
        // This window already consumed the current revision. Other windows
        // retain their own revision and still wake for shared state changes.
        if let Some(source) = self.source.upgrade() {
            self.control.revision.store(source.revision.load(Ordering::Acquire), Ordering::Release);
        }
        *self.control.not_before.lock().unwrap() = Instant::now() + delay;
        self.control.notified.store(false, Ordering::Release);
    }
}
impl Drop for Subscription {
    fn drop(&mut self) {
        self.control.stop.store(true, Ordering::Release);
        #[cfg(unix)]
        if let Some(w) = &self.interrupt { w.signal(); }
    }
}
