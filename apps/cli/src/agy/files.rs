//! Wake the AGY bridge when its client log or a hook marker changes.
//!
//! A wake only means "scan again". Receive it before scanning, so a change
//! made during the scan leaves another wake. Poll while `healthy` is false.
use notify::{Event, EventHandler, EventKind, RecursiveMode, Watcher, event::ModifyKind};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::SyncSender,
    },
};

// FSEvents reports a write only once the file closes, and AGY keeps its log
// open. Naming kqueue makes a build without notify's `macos_kqueue` fail.
#[cfg(target_os = "macos")]
type Backend = notify::KqueueWatcher;
#[cfg(not(target_os = "macos"))]
type Backend = notify::RecommendedWatcher;

enum Wanted {
    Log(OsString),
    Markers,
}

impl Wanted {
    fn matches(&self, path: &Path) -> bool {
        // Compare names only: a backend may resolve links in the directory.
        let Some(name) = path.file_name() else {
            return false;
        };
        match self {
            Self::Log(log) => name == log,
            Self::Markers => name.to_str().is_some_and(|name| {
                name.starts_with(".graffitty-start-") || name.starts_with(".graffitty-stop-")
            }),
        }
    }
}

struct Handler {
    root: PathBuf,
    wanted: Wanted,
    live: Arc<AtomicBool>,
    wake: SyncSender<()>,
}

impl Handler {
    fn wake(&self) {
        // A full channel already holds a wake. Never block the watcher thread.
        let _ = self.wake.try_send(());
    }

    fn fail(&self) {
        // Once only, so a broken watch cannot wake the bridge in a loop.
        if self.live.swap(false, Ordering::AcqRel) {
            self.wake();
        }
    }
}

impl EventHandler for Handler {
    fn handle_event(&mut self, event: notify::Result<Event>) {
        if !self.live.load(Ordering::Acquire) {
            return;
        }
        let Ok(event) = event else { return self.fail() };
        if event.need_rescan() {
            return self.wake();
        }
        let root = event.paths.contains(&self.root);
        let changed = match event.kind {
            // Scanning opens and reads these files.
            EventKind::Access(_) | EventKind::Modify(ModifyKind::Metadata(_)) => false,
            // The watch does not follow a moved or deleted root.
            EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_)) if root => {
                return self.fail();
            }
            // The bridge removes markers itself.
            EventKind::Remove(_) => false,
            // kqueue only knows that the directory changed. notify then names
            // any file it has not seen, which may not be the new marker.
            EventKind::Create(_) if cfg!(target_os = "macos") => true,
            _ => root || event.paths.iter().any(|path| self.wanted.matches(path)),
        };
        if changed {
            self.wake();
        }
    }
}

impl Drop for Handler {
    fn drop(&mut self) {
        // The watcher thread ended without `Watch` asking it to.
        self.fail();
    }
}

struct Watch {
    root: PathBuf,
    live: Arc<AtomicBool>,
    watcher: Option<Backend>,
}

impl Watch {
    fn new(root: &Path, wanted: Wanted, wake: &SyncSender<()>) -> Option<Self> {
        let live = Arc::new(AtomicBool::new(false));
        let watcher = Backend::new(
            Handler {
                root: root.into(),
                wanted,
                live: live.clone(),
                wake: wake.clone(),
            },
            notify::Config::default(),
        )
        .ok()?;
        let mut watch = Self {
            root: root.into(),
            live,
            watcher: Some(watcher),
        };
        watch.live.store(true, Ordering::Release);
        watch
            .watcher
            .as_mut()?
            .watch(root, RecursiveMode::NonRecursive)
            .ok()?;
        // Changes made before the watch started have no event.
        let _ = wake.try_send(());
        Some(watch)
    }

    fn healthy(&self) -> bool {
        // Windows drops the watch on a deleted directory without an event.
        self.live.load(Ordering::Acquire) && self.root.exists()
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        // Ignore late events and the handler's own drop.
        self.live.store(false, Ordering::Release);
        // notify panics when it stops a kqueue thread that already ended, so
        // leak the handle if the handler is gone.
        if cfg!(target_os = "macos") && Arc::strong_count(&self.live) == 1 {
            std::mem::forget(self.watcher.take());
        }
    }
}

pub(super) struct Files {
    log: Watch,
    markers: Option<Watch>,
    missing: bool,
    wake: SyncSender<()>,
}

impl Files {
    /// Watches the existing file `log`. `wake` needs a capacity of at least
    /// one: a rendezvous channel loses wakes sent during a scan.
    pub(super) fn new(log: &Path, wake: SyncSender<()>) -> Option<Self> {
        let name = log.file_name()?.to_owned();
        // A kqueue directory watch does not report writes to its files.
        let root = if cfg!(target_os = "macos") {
            log
        } else {
            log.parent()?
        };
        let log = Watch::new(root, Wanted::Log(name), &wake)?;
        Some(Self {
            log,
            markers: None,
            missing: false,
            wake,
        })
    }

    /// Replaces the watched marker directory. False means poll for markers.
    /// Repeating a healthy directory does nothing; an unhealthy one is retried.
    pub(super) fn set_markers(&mut self, dir: Option<&Path>) -> bool {
        if let (Some(dir), Some(watch)) = (dir, &self.markers)
            && watch.root == dir
            && watch.healthy()
        {
            return true;
        }
        self.markers = None;
        self.markers = dir.and_then(|dir| Watch::new(dir, Wanted::Markers, &self.wake));
        self.missing = dir.is_some() && self.markers.is_none();
        !self.missing
    }

    pub(super) fn healthy(&self) -> bool {
        !self.missing && self.log.healthy() && self.markers.as_ref().is_none_or(Watch::healthy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{
        AccessKind, AccessMode, CreateKind, DataChange, Flag, MetadataKind, RemoveKind, RenameMode,
    };
    use std::{
        fs::{self, File},
        io::Write,
        sync::mpsc::{Receiver, sync_channel},
        time::Duration,
    };

    const START: &str = ".graffitty-start-1";

    fn woke(wakes: &Receiver<()>) -> bool {
        wakes.recv_timeout(Duration::from_secs(5)).is_ok()
    }
    /// Waits until no wake has arrived for a while.
    fn settle(wakes: &Receiver<()>) {
        while wakes.recv_timeout(Duration::from_millis(300)).is_ok() {}
    }
    fn quiet(wakes: &Receiver<()>) -> bool {
        wakes.recv_timeout(Duration::from_millis(500)).is_err()
    }
    fn persist(dir: &Path, name: &str) {
        let mut file = tempfile::NamedTempFile::new_in(dir).unwrap();
        file.write_all(b"{}").unwrap();
        file.persist(dir.join(name)).unwrap();
    }
    fn handler(wanted: Wanted) -> (Handler, Receiver<()>) {
        let (wake, wakes) = sync_channel(1);
        let live = Arc::new(AtomicBool::new(true));
        (
            Handler {
                root: "/logs".into(),
                wanted,
                live,
                wake,
            },
            wakes,
        )
    }
    fn event(kind: EventKind, name: &str) -> notify::Result<Event> {
        Ok(Event::new(kind).add_path(Path::new("/logs").join(name)))
    }

    #[test]
    fn only_marker_changes_wake() {
        let (mut handler, wakes) = handler(Wanted::Markers);
        let data = EventKind::Modify(ModifyKind::Data(DataChange::Any));
        let renamed = EventKind::Modify(ModifyKind::Name(RenameMode::To));
        for name in [START, ".graffitty-stop-1"] {
            for kind in [EventKind::Create(CreateKind::File), data, renamed] {
                handler.handle_event(event(kind, name));
                assert!(wakes.try_recv().is_ok(), "{kind:?} {name}");
            }
            for kind in [
                EventKind::Access(AccessKind::Read),
                EventKind::Access(AccessKind::Close(AccessMode::Write)),
                EventKind::Modify(ModifyKind::Metadata(MetadataKind::Any)),
                EventKind::Remove(RemoveKind::File),
            ] {
                handler.handle_event(event(kind, name));
                assert!(wakes.try_recv().is_err(), "{kind:?} {name}");
            }
        }
        for name in ["transcript.jsonl", ".graffitty-active", ".graffitty-lock"] {
            for kind in [data, renamed] {
                handler.handle_event(event(kind, name));
                assert!(wakes.try_recv().is_err(), "{kind:?} {name}");
            }
        }
        assert!(handler.live.load(Ordering::Acquire));
    }

    #[test]
    fn dropped_events_rescan_and_errors_wake_once() {
        let (mut first, wakes) = handler(Wanted::Log("client.log".into()));
        first.handle_event(Ok(Event::new(EventKind::Other).set_flag(Flag::Rescan)));
        assert!(wakes.try_recv().is_ok());
        assert!(first.live.load(Ordering::Acquire));
        for _ in 0..2 {
            first.handle_event(Err(notify::Error::generic("broken")));
        }
        assert!(!first.live.load(Ordering::Acquire));
        assert!(wakes.try_recv().is_ok());
        assert!(wakes.try_recv().is_err());

        let (mut moved, wakes) = handler(Wanted::Markers);
        let kind = EventKind::Modify(ModifyKind::Name(RenameMode::From));
        moved.handle_event(Ok(Event::new(kind).add_path("/logs".into())));
        assert!(!moved.live.load(Ordering::Acquire));
        assert!(wakes.try_recv().is_ok());

        let (ended, wakes) = handler(Wanted::Markers);
        let live = ended.live.clone();
        drop(ended);
        assert!(
            !live.load(Ordering::Acquire),
            "A stopped watcher thread is unhealthy"
        );
        assert!(wakes.try_recv().is_ok());
    }

    #[test]
    fn a_full_channel_never_blocks() {
        let (mut handler, wakes) = handler(Wanted::Markers);
        for _ in 0..1000 {
            handler.handle_event(event(EventKind::Create(CreateKind::File), START));
        }
        assert_eq!(wakes.try_iter().count(), 1);
    }

    // Windows can delay write events until the file closes.
    #[cfg(not(windows))]
    #[test]
    fn writes_to_an_open_log_wake_but_reads_do_not() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("client.log");
        let mut log = File::create_new(&path).unwrap();
        let (wake, wakes) = sync_channel(1);
        let files = Files::new(&path, wake).unwrap();
        settle(&wakes);
        for _ in 0..3 {
            log.write_all(b"line\n").unwrap();
            assert!(woke(&wakes));
            settle(&wakes);
            fs::read(&path).unwrap();
            assert!(quiet(&wakes), "Reading must not wake the reader");
        }
        assert!(files.healthy());
    }

    #[test]
    fn markers_wake_when_present_created_and_replaced() {
        let (home, first, second) = (
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
        );
        let log = home.path().join("client.log");
        File::create_new(&log).unwrap();
        // An unrelated file must not hide a marker that arrives after it.
        fs::write(first.path().join("transcript.jsonl"), "").unwrap();
        let (wake, wakes) = sync_channel(1);
        let mut files = Files::new(&log, wake).unwrap();
        settle(&wakes);

        assert!(files.set_markers(Some(first.path())));
        assert!(woke(&wakes), "Scan for markers written before the watch");
        settle(&wakes);
        for _ in 0..3 {
            persist(first.path(), START);
            assert!(woke(&wakes));
            settle(&wakes);
        }
        assert!(files.set_markers(Some(first.path())));
        assert!(quiet(&wakes), "Repeating a directory does nothing");

        assert!(files.set_markers(Some(second.path())));
        settle(&wakes);
        persist(first.path(), START);
        assert!(quiet(&wakes), "The old directory is no longer watched");
        persist(second.path(), START);
        assert!(woke(&wakes));

        assert!(files.set_markers(None));
        settle(&wakes);
        persist(second.path(), START);
        assert!(quiet(&wakes));
        assert!(files.healthy());
    }

    #[test]
    fn a_missing_directory_is_unhealthy_until_it_can_be_watched() {
        let home = tempfile::tempdir().unwrap();
        let log = home.path().join("client.log");
        let (wake, wakes) = sync_channel(1);
        File::create_new(&log).unwrap();
        let mut files = Files::new(&log, wake).unwrap();
        settle(&wakes);
        let markers = home.path().join("markers");
        assert!(!files.set_markers(Some(&markers)));
        assert!(!files.healthy());
        assert!(quiet(&wakes), "A failed retry must not cause another");
        fs::create_dir(&markers).unwrap();
        assert!(files.set_markers(Some(&markers)));
        assert!(files.healthy());
        fs::remove_dir(&markers).unwrap();
        assert!(!files.healthy());
        assert!(files.set_markers(None));
        assert!(files.healthy());
    }
}
