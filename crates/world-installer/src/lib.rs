//! Installs downloadable Bevy Lua worlds for the app and `gft world install`.
//!
//! Catalog installs verify the ZIP against its published world.json before extraction.
//! [`Installer::status`] is cheap enough to call every frame.
//!
//! [`Installer::import_zip`] installs a personal world from a local ZIP or tar.zst, on
//! the caller's worker thread and without the network;
//! [`Installer::import_url`] downloads that archive from a public HTTPS URL
//! first. The top folder's world.json supplies a [`custom_id`]. It goes
//! to `<worlds_dir>/custom/<id>`, listed by [`Installer::custom_ids`] and
//! deleted by [`Installer::remove_custom`]. Imports never install a
//! [`CATALOG`] world.
//!
//! - A verified archive without an init.lua stays on disk for manual removal.
//! - Reject unsafe archive paths and corrupt downloads before publishing files.
//! - Hidden `.<id>-…` scratch entries are removed on failure and at startup.
//!
//! Use one `Installer` per worlds folder.

mod archive;
mod manifest;
pub use manifest::{Manifest, Preset};
mod public;
mod release;
mod storage;

pub use release::Release;

use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

#[cfg(test)]
mod tests;

/// A world that can be downloaded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The folder name under the worlds folder, and the world's id.
    pub id: &'static str,
    /// Display name.
    pub name: &'static str,
    pub manifest_url: &'static str,
    /// The latest release's archive size; 0 until its metadata is fetched.
    /// [`Installer::entry`] returns it filled in.
    pub download_bytes: u64,
}

pub const CATALOG: &[Entry] = &[Entry {
    id: "bistro",
    name: "Bistro",
    manifest_url: "https://cdn.graffitty.com/worlds/bistro/world.json",
    download_bytes: 0,
}];

#[derive(Debug, Clone, PartialEq)]
pub enum Prepared {
    Installed(String),
    Preview(Preview),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Preview {
    pub release: Release,
    pub thumbnail: Option<Vec<u8>>,
}

fn thumbnail(reader: impl Read) -> io::Result<Vec<u8>> {
    const LIMIT: u64 = 4 << 20;
    let mut bytes = Vec::new();
    reader.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.is_empty() || bytes.len() as u64 > LIMIT {
        return Err(invalid("invalid thumbnail size"));
    }
    Ok(bytes)
}

const RESERVED: &[&str] = &["flat-2d", "flat-3d"];

/// The longest [`custom_id`].
pub const MAX_CUSTOM_ID: usize = 48;

/// The folder under the worlds folder that holds custom worlds.
const CUSTOM_DIR: &str = "custom";

/// The largest zip [`Installer::import_url`] downloads.
pub const MAX_DOWNLOAD: u64 = 4 << 30;

/// How often a download re-checks free space.
const SPACE_CHECK: u64 = 64 << 20;

/// `id` can name a personal world: 1 to [`MAX_CUSTOM_ID`] ASCII lowercase
/// letters, digits and inner hyphens, and not a built-in or [`CATALOG`] id.
pub fn custom_id(id: &str) -> bool {
    id_shape(id) && !RESERVED.contains(&id) && !CATALOG.iter().any(|entry| entry.id == id)
}

/// The form of a [`custom_id`], ignoring which ids are taken.
fn id_shape(id: &str) -> bool {
    let bytes = id.as_bytes();
    (1..=MAX_CUSTOM_ID).contains(&bytes.len())
        && bytes.iter().all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !id.starts_with('-')
        && !id.ends_with('-')
}

/// Free space kept beyond what a step writes.
const STORAGE_MARGIN: u64 = 64 << 20;

/// The most an archive may unpack to.
const MAX_UNPACKED: u64 = 16 << 30;

/// How long an idle on-disk status probe is reused before re-checking for
/// external filesystem changes.
const DISK_REFRESH_INTERVAL: Duration = Duration::from_secs(2);

/// What a world's job is doing. `bytes` / `total_bytes` in [`Status`]
/// count different things per stage.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Stage {
    /// No job. `bytes` and `total_bytes` are the installed size, or 0.
    #[default]
    Idle,
    /// Reading published world.json. Both 0.
    Checking,
    /// Downloading: bytes received of the release's size.
    Downloading,
    /// Checking the download's size, SHA-256 and zip directory: the
    /// download's size, as both.
    Verifying,
    /// Unpacking: bytes written of the unpacked size.
    Extracting,
    /// Moving the unpacked world into place: the unpacked size, as both.
    Installing,
    /// Deleting the world. Both 0.
    Removing,
}

/// One world's state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Status {
    /// Extracted files exist but there is no init.lua. Keep them until removal.
    pub incompatible: bool,
    /// The world folder contains an init.lua file.
    pub installed: bool,
    pub stage: Stage,
    /// Progress during `Downloading` and `Extracting`; see [`Stage`].
    pub bytes: u64,
    /// What `bytes` counts up to; 0 when unknown.
    pub total_bytes: u64,
    /// `stage` is not `Idle`.
    pub busy: bool,
    /// The latest release lacks this world's archive.
    pub unpublished: bool,
    /// An explicit install or removal failed. See [`Installer::last_error`].
    pub error: bool,
}

type Fetch = dyn Fn(&str) -> io::Result<Box<dyn Read + Send>> + Send + Sync;

type Counts = (Stage, u64, u64);

/// A running job's stage and counts.
#[derive(Default)]
struct Progress {
    now: Mutex<Counts>,
    /// Every change, for tests.
    #[cfg(test)]
    log: Arc<Mutex<Vec<Counts>>>,
}

impl Progress {
    fn update(&self, change: impl FnOnce(&mut Counts)) {
        let mut now = self.now.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        change(&mut now);
        #[cfg(test)]
        self.log.lock().unwrap().push(*now);
    }

    fn set(&self, stage: Stage, bytes: u64, total: u64) {
        self.update(|now| *now = (stage, bytes, total));
    }

    fn bytes(&self, bytes: u64) {
        self.update(|now| now.1 = bytes);
    }

    fn get(&self) -> Counts {
        *self.now.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Work {
    Refresh,
    Install,
    Remove,
}

/// Cached on-disk state for one catalog world, refreshed on the worker thread
/// when a job finishes and lazily on idle polls after [`DISK_REFRESH_INTERVAL`].
#[derive(Clone, Copy)]
struct DiskState {
    present: bool,
    installed: bool,
    size: Option<u64>,
    checked_at: Instant,
}

#[derive(Default)]
struct Job {
    busy: bool,
    /// Active work kind while `busy` is true.
    work: Option<Work>,
    error: Option<String>,
    /// Whether the recorded `error` came from a removal.
    remove_error: bool,
    unpublished: bool,
    progress: Arc<Progress>,
    cancel: Arc<AtomicBool>,
    /// `remove` was asked for during another job.
    remove_after: bool,
    /// Last observed on-disk state for this world.
    disk: Option<DiskState>,
    // Cache misses too. Installing or removing a world resets its job.
    manifest: Option<Option<Arc<Manifest>>>,
}

/// Where one job's world lives: a catalog world or a custom import.
#[derive(Clone)]
struct Target {
    id: String,
    /// For messages: the catalog name, or the custom id.
    name: String,
    /// The folder holding `<id>`.
    dir: PathBuf,
}

impl Target {
    fn folder(&self) -> PathBuf {
        self.dir.join(&self.id)
    }
}

struct Shared {
    worlds_dir: PathBuf,
    catalog: &'static [Entry],
    /// Catalog metadata and assets.
    fetch: Arc<Fetch>,
    /// User-chosen zip URLs, already checked by [`public::check_url`].
    public: Arc<Fetch>,
    jobs: Mutex<HashMap<String, Job>>,
    /// The latest release metadata fetched for each world.
    thumbnails: Mutex<HashMap<String,Arc<Vec<u8>>>>,
    releases: Mutex<HashMap<String, Release>>,
    #[cfg(test)]
    log: Arc<Mutex<Vec<Counts>>>,
    #[cfg(test)]
    probes: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    now_offset_ms: AtomicU64,
}

impl Shared {
    fn now(&self) -> Instant {
        #[cfg(test)]
        {
            Instant::now() + Duration::from_millis(self.now_offset_ms.load(Ordering::Relaxed))
        }
        #[cfg(not(test))]
        {
            Instant::now()
        }
    }

    fn jobs(&self) -> MutexGuard<'_, HashMap<String, Job>> {
        self.jobs.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn releases(&self) -> MutexGuard<'_, HashMap<String, Release>> {
        self.releases.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn entry(&self, id: &str) -> Option<&'static Entry> {
        self.catalog.iter().find(|entry| entry.id == id)
    }

    fn custom_dir(&self) -> PathBuf {
        self.worlds_dir.join(CUSTOM_DIR)
    }

    fn custom(&self, id: &str) -> bool {
        custom_id(id) && self.entry(id).is_none()
    }

    fn target(&self, id: &str) -> Option<Target> {
        if let Some(entry) = self.entry(id) {
            return Some(Target { id: entry.id.to_owned(), name: entry.name.to_owned(), dir: self.worlds_dir.clone() });
        }
        self.custom(id).then(|| Target { id: id.to_owned(), name: id.to_owned(), dir: self.custom_dir() })
    }

    /// Fetches and remembers `entry`'s latest release.
    fn refresh(&self, entry: &Entry, cancel: &AtomicBool) -> io::Result<()> {
        let path = self.worlds_dir.join(format!(".{}-thumbnail", entry.id));
        let store = |bytes| {
            self.thumbnails.lock().unwrap().insert(entry.id.to_owned(), Arc::new(bytes));
        };
        if path.symlink_metadata().is_ok_and(|m| m.is_file())
            && let Ok(bytes) = fs::File::open(&path).and_then(thumbnail)
        {
            store(bytes);
        }
        if cancel.load(Ordering::Relaxed) {
            return Err(cancelled());
        }
        let release = self.latest(entry)?;
        if cancel.load(Ordering::Relaxed) {
            return Err(cancelled());
        }
        if let Ok(bytes) = (self.fetch)(&release.thumbnail_url).and_then(thumbnail) {
            if cancel.load(Ordering::Relaxed) {
                return Err(cancelled());
            }
            if fs::create_dir_all(&self.worlds_dir).is_ok() {
                let temp = scratch(&self.worlds_dir, entry.id, "download");
                let _guard = Scratch(vec![temp.clone()]);
                let _ = private_file(&temp)
                    .and_then(|mut file| file.write_all(&bytes))
                    .and_then(|_| fs::rename(&temp, &path));
            }
            store(bytes);
        }
        Ok(())
    }

    fn latest(&self, entry: &Entry) -> io::Result<Release> {
        let mut body = String::new();
        (self.fetch)(entry.manifest_url)?
            .take(release::MAX_METADATA + 1)
            .read_to_string(&mut body)?;
        let release = Release::parse(&body, entry.manifest_url, Some(entry.id))?;
        self.releases().insert(entry.id.to_owned(), release.clone());
        Ok(release)
    }
}

/// Installs and removes [`CATALOG`] and custom worlds in one worlds folder.
pub struct Installer {
    shared: Arc<Shared>,
    import: Option<Arc<Progress>>,
    import_cancel: Option<Arc<AtomicBool>>,
}

/// One personal import, including the download before the ID is known.
pub struct ImportProgress {
    progress: Arc<Progress>,
    cancel: Arc<AtomicBool>,
}

impl ImportProgress {
    pub fn status(&self) -> Status {
        let (stage, bytes, total_bytes) = self.progress.get();
        Status { stage, bytes, total_bytes, busy: stage != Stage::Idle, ..Status::default() }
    }

    /// Signals this tracked personal import to stop.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

impl Installer {
    /// Share jobs and disk state, but keep each dialog's transfer counts separate.
    pub fn track_import(&self) -> (Self, ImportProgress) {
        let progress = self.progress();
        let cancel = Arc::new(AtomicBool::new(false));
        progress.set(Stage::Checking, 0, 0);
        (
            Self {
                shared: self.shared.clone(),
                import: Some(progress.clone()),
                import_cancel: Some(cancel.clone()),
            },
            ImportProgress { progress, cancel },
        )
    }

    fn import_progress(&self) -> Arc<Progress> {
        self.import.clone().unwrap_or_else(|| self.progress())
    }

    fn import_cancel(&self) -> Arc<AtomicBool> {
        self.import_cancel.clone().unwrap_or_else(|| Arc::new(AtomicBool::new(false)))
    }
}

impl Installer {
    /// Catalog worlds go to `<worlds_dir>/<id>`, custom ones to
    /// `<worlds_dir>/custom/<id>`. Scratch files left by an earlier run are
    /// removed now.
    pub fn new(worlds_dir: PathBuf) -> Self {
        Self::with_fetchers(worlds_dir, CATALOG, Arc::new(public::get), Arc::new(public::get))
    }

    /// Installs only [`CATALOG`] worlds, into a folder where people also keep
    /// their own. Never touches another folder there: even one named `custom`
    /// is a person's world, not [`Installer::new`]'s import folder.
    pub fn catalog_only(worlds_dir: PathBuf) -> Self {
        Self::without_cleanup(worlds_dir, CATALOG, Arc::new(public::get), Arc::new(public::get))
    }

    /// Serves both catalog and imported URLs from `fetch`, for tests.
    #[cfg(test)]
    fn with_source(worlds_dir: PathBuf, catalog: &'static [Entry], fetch: Box<Fetch>) -> Self {
        let fetch: Arc<Fetch> = Arc::from(fetch);
        Self::with_fetchers(worlds_dir, catalog, fetch.clone(), fetch)
    }

    fn with_fetchers(worlds_dir: PathBuf, catalog: &'static [Entry], fetch: Arc<Fetch>, public: Arc<Fetch>) -> Self {
        for entry in catalog {
            remove_scratch(&worlds_dir, entry.id);
        }
        remove_hidden(&worlds_dir.join(CUSTOM_DIR));
        Self::without_cleanup(worlds_dir, catalog, fetch, public)
    }

    fn without_cleanup(worlds_dir: PathBuf, catalog: &'static [Entry], fetch: Arc<Fetch>, public: Arc<Fetch>) -> Self {
        let shared = Shared {
            worlds_dir,
            catalog,
            fetch,
            public,
            jobs: Mutex::default(),
            thumbnails: Mutex::default(),
            releases: Mutex::default(),
            #[cfg(test)]
            log: Arc::default(),
            #[cfg(test)]
            probes: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            now_offset_ms: AtomicU64::new(0),
        };
        Self { shared: Arc::new(shared), import: None, import_cancel: None }
    }

    #[cfg(test)]
    fn probe_count(&self) -> usize {
        self.shared.probes.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    fn advance_clock(&self, by: Duration) {
        let ms = u64::try_from(by.as_millis()).unwrap_or(u64::MAX);
        self.shared.now_offset_ms.fetch_add(ms, Ordering::Relaxed);
    }

    /// The catalog entry, with `download_bytes` from the latest release
    /// metadata once fetched.
    pub fn entry(&self, id: &str) -> Option<Entry> {
        let entry = *self.shared.entry(id)?;
        let size = self.shared.releases().get(id).map_or(0, |release| release.size);
        Some(Entry { download_bytes: size, ..entry })
    }

    /// The last cached catalog thumbnail, including offline.
    pub fn catalog_thumbnail(&self, id: &str) -> Option<Arc<Vec<u8>>> {
        self.shared.thumbnails.lock().unwrap().get(id).cloned()
    }

    /// Fetches `id`'s published release on the calling thread.
    pub fn latest(&self, id: &str) -> io::Result<Release> {
        let entry = self.shared.entry(id).ok_or_else(|| invalid(format!("{id} is not in the world catalog")))?;
        self.shared.latest(entry)
    }

    pub fn release(&self, id: &str) -> Option<Release> {
        self.shared.releases().get(id).cloned()
    }

    /// `id`'s state. An id outside the catalog that is not a [`custom_id`]
    /// is never installed.
    pub fn status(&self, id: &str) -> Status {
        let shared = &self.shared;
        let target = shared.target(id);
        let mut jobs = shared.jobs();
        let job = jobs.entry(id.to_owned()).or_default();
        let now = shared.now();
        let disk = target.map(|target| {
            let needs_probe = match job.disk {
                None => true,
                Some(_) if job.busy => false,
                Some(disk) => now.saturating_duration_since(disk.checked_at) >= DISK_REFRESH_INTERVAL,
            };
            if needs_probe {
                let probed = probe_disk(shared, &target, !job.busy);
                job.disk = Some(probed);
                probed
            } else {
                let mut disk = job.disk.unwrap();
                if !job.busy && disk.present && disk.size.is_none() {
                    disk.size = Some(folder_size(&target.folder()));
                    job.disk = Some(disk);
                }
                disk
            }
        });
        let installed = disk.is_some_and(|disk| disk.installed);
        let (stage, bytes, total_bytes) = if job.busy {
            job.progress.get()
        } else if let Some(size) = disk.filter(|disk| disk.present).and_then(|disk| disk.size) {
            (Stage::Idle, size, size)
        } else {
            (Stage::Idle, 0, 0)
        };
        Status { incompatible: disk.is_some_and(|d| d.present && !d.installed), installed, stage, bytes, total_bytes, busy: job.busy, unpublished: job.unpublished, error: job.error.is_some() }
    }

    /// Why the last job for `id` failed.
    pub fn last_error(&self, id: &str) -> Option<String> {
        self.shared.jobs().get(id).and_then(|job| job.error.clone())
    }

    /// Whether the recorded failure for `id` came from a removal.
    pub fn removal_failed(&self, id: &str) -> bool {
        self.shared
            .jobs()
            .get(id)
            .is_some_and(|job| job.error.is_some() && job.remove_error)
    }

    /// Fetches `id`'s latest release metadata in the background, so
    /// [`Installer::entry`] can show the download size. Ignored while busy.
    pub fn refresh(&self, id: &str) {
        self.run(id, Work::Refresh);
    }

    /// Downloads and installs `id`'s latest release in the background,
    /// replacing an installed copy only once the new one is unpacked and
    /// checked. Ignored while busy.
    pub fn install(&self, id: &str) {
        self.run(id, Work::Install);
    }

    /// Cancels an active install or release check for `id` without removing an
    /// already-installed world. Returns `true` when an in-progress job was signalled.
    pub fn cancel(&self, id: &str) -> bool {
        let mut jobs = self.shared.jobs();
        let Some(job) = jobs.get_mut(id) else {
            return false;
        };
        if !job.busy || matches!(job.work, Some(Work::Remove)) {
            return false;
        }
        job.cancel.store(true, Ordering::Relaxed);
        true
    }

    /// Removes `id` in the background. During another job it cancels that
    /// job and then removes any installed copy. Also removes custom worlds.
    pub fn remove(&self, id: &str) {
        {
            let mut jobs = self.shared.jobs();
            let job = jobs.entry(id.to_owned()).or_default();
            if job.busy {
                job.remove_after = true;
                job.cancel.store(true, Ordering::Relaxed);
                return;
            }
        }
        self.run(id, Work::Remove);
    }

    /// Installs the personal world in the local archive at `path` on the calling
    /// thread, which should be a background worker, and returns its id. Uses
    /// no network.
    ///
    /// The archive holds one folder with init.lua and world.json, which supplies
    /// the [`custom_id`]. `validate(id, folder)` checks the unpacked
    /// folder before it moves to `<worlds_dir>/custom/<id>`; its error
    /// installs nothing. An existing world is never replaced: remove it
    /// first. Once the archive's folder is read, [`Installer::status`] reports
    /// progress and [`Installer::remove`] cancels the import.
    pub fn import_zip(&self, path: &Path, validate: impl FnOnce(&str, &Path) -> io::Result<()>) -> io::Result<String> {
        self.open_import(path, None, None, validate)
    }

    /// Installs a direct archive or a published release on the calling thread.
    /// Interactive callers use `prepare_url` to preview before downloading.
    ///
    /// `url` and every redirect must be HTTPS without credentials, to a
    /// public address: never localhost or a private network, and never
    /// through a proxy. The download stops past [`MAX_DOWNLOAD`] bytes or
    /// when free space runs low. Errors never quote the URL. The id is
    /// known only once the download is read, so [`Installer::status`]
    /// shows nothing until then.
    pub fn import_url(&self, url: &str, validate: impl FnOnce(&str, &Path) -> io::Result<()>) -> io::Result<String> {
        let mut validate = Some(validate);
        match self.prepare(url, false, |id, dir| validate.take().unwrap()(id, dir))? {
            Prepared::Installed(id) => Ok(id),
            Prepared::Preview(preview) => self.install_preview(&preview, validate.unwrap()),
        }
    }

    /// Install direct archive links immediately. For a published manifest return
    /// only the checked metadata and optional preview image.
    pub fn prepare_url(&self, url: &str, validate: impl FnOnce(&str, &Path) -> io::Result<()>) -> io::Result<Prepared> {
        self.prepare(url, true, validate)
    }

    fn prepare(&self, url: &str, preview: bool, validate: impl FnOnce(&str, &Path) -> io::Result<()>) -> io::Result<Prepared> {
        use std::io::BufRead;
        let cancel = self.import_cancel();
        if cancel.load(Ordering::Relaxed) {
            return Err(cancelled());
        }
        public::check_url(url)?;
        let mut body = io::BufReader::new((self.shared.public)(url)?);
        if cancel.load(Ordering::Relaxed) {
            return Err(cancelled());
        }
        let first = body.fill_buf()?.first().copied();
        if url.split('?').next().unwrap_or("").ends_with(".json") || first.is_some_and(|b| b == b'{' || b.is_ascii_whitespace()) {
            let mut text = String::new();
            body.take(manifest::LIMIT + 1).read_to_string(&mut text)?;
            if cancel.load(Ordering::Relaxed) {
                return Err(cancelled());
            }
            let release = Release::parse(&text, url, None)?;
            if !self.shared.custom(&release.manifest.id) {
                return Err(invalid(format!("world.json: {} is reserved", release.manifest.id)));
            }
            let picture = if preview {
                if cancel.load(Ordering::Relaxed) {
                    return Err(cancelled());
                }
                (self.shared.public)(&release.thumbnail_url).and_then(thumbnail).ok()
            } else {
                None
            };
            if cancel.load(Ordering::Relaxed) {
                return Err(cancelled());
            }
            return Ok(Prepared::Preview(Preview {
                release,
                thumbnail: picture,
            }));
        }
        let dir = self.shared.custom_dir();
        fs::create_dir_all(&dir)?;
        // No world owns this scratch: its id part is empty.
        let download = scratch(&dir, "", "download");
        let _scratch = Scratch(vec![download.clone()]);
        let progress = self.import_progress();
        progress.set(Stage::Downloading, 0, 0);
        save_bounded(Box::new(body), &download, MAX_DOWNLOAD, &dir, &progress, &cancel)?;
        if cancel.load(Ordering::Relaxed) {
            return Err(cancelled());
        }
        progress.set(Stage::Verifying, 0, 0);
        self.open_import(&download, None, Some(_scratch), validate).map(Prepared::Installed)
    }

    pub fn install_preview(&self, preview: &Preview, validate: impl FnOnce(&str, &Path) -> io::Result<()>) -> io::Result<String> {
        let cancel = self.import_cancel();
        if cancel.load(Ordering::Relaxed) {
            return Err(cancelled());
        }
        let release = &preview.release;
        let folder = self
            .custom_folder(&release.manifest.id)
            .ok_or_else(|| invalid("reserved world.json id"))?;
        if folder.symlink_metadata().is_ok() {
            return Err(already_installed(&release.manifest.name));
        }
        let dir = self.shared.custom_dir();
        fs::create_dir_all(&dir)?;
        ensure_space(&dir, &release.manifest.name, release.size)?;
        let path = scratch(&dir, "", "download");
        let _scratch = Scratch(vec![path.clone()]);
        let progress = self.import_progress();
        progress.set(Stage::Downloading, 0, release.size);
        save_verified(
            (self.shared.public)(&release.url)?,
            &path,
            release,
            &progress,
            &cancel,
        )?;
        self.open_import(&path, Some(preview), Some(_scratch), validate)
    }

    /// Deletes the custom world `id` now. During its import it cancels the
    /// import, which then deletes anything installed.
    pub fn remove_custom(&self, id: &str) -> io::Result<()> {
        let shared = &self.shared;
        if !shared.custom(id) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a custom world ID"));
        }
        let target = shared.target(id).expect("a custom ID has a target");
        {
            let mut jobs = shared.jobs();
            let job = jobs.entry(id.to_owned()).or_default();
            if job.busy {
                job.remove_after = true;
                job.cancel.store(true, Ordering::Relaxed);
                return Ok(());
            }
            let progress = self.progress();
            progress.set(Stage::Removing, 0, 0);
            *job = Job { busy: true, work: Some(Work::Remove), progress, ..Job::default() };
        }
        let result = remove(&target.dir, id);
        finish(shared, &target, Work::Remove, copy(&result));
        result
    }

    /// The custom worlds' folder names, sorted. A listed folder may lack
    /// its init.lua if it was edited outside the app; see
    /// [`Installer::status`].
    pub fn custom_ids(&self) -> Vec<String> {
        let shared = &self.shared;
        let Ok(entries) = fs::read_dir(shared.custom_dir()) else { return Vec::new() };
        let mut ids: Vec<String> = entries
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|id| shared.custom(id))
            .collect();
        ids.sort_unstable();
        ids
    }

    /// Where the custom world `id` is or would be installed.
    pub fn custom_folder(&self, id: &str) -> Option<PathBuf> {
        self.shared.custom(id).then(|| self.shared.custom_dir().join(id))
    }

    /// The installed file, including author-defined fields, read only on expansion.
    pub fn manifest_text(&self, id: &str) -> Option<String> {
        let folder = self.shared.target(id)?.folder();
        String::from_utf8(Manifest::bytes(&folder).ok()?).ok()
    }

    pub fn manifest(&self, id: &str) -> Option<Arc<Manifest>> {
        let folder = self.shared.target(id)?.folder();
        let mut jobs = self.shared.jobs();
        let job = jobs.entry(id.to_owned()).or_default();
        job.manifest
            .get_or_insert_with(|| {
                Manifest::read_for(&folder, self.shared.entry(id).map(|e| e.id))
                    .ok()
                    .filter(|m| m.id == id)
                    .map(Arc::new)
            })
            .clone()
    }

    /// Read the installed version even if a newer download is available.
    pub fn installed_version(&self, id: &str) -> Option<String> {
        self.shared.entry(id)?;
        Some(self.manifest(id)?.version.clone())
    }

    fn progress(&self) -> Arc<Progress> {
        Arc::new(Progress {
            #[cfg(test)]
            log: self.shared.log.clone(),
            ..Progress::default()
        })
    }

    fn open_import(&self, path: &Path, preview: Option<&Preview>, scratch: Option<Scratch>,
        validate: impl FnOnce(&str, &Path) -> io::Result<()>) -> io::Result<String> {
        let pending = LockedArchive { path: path.to_owned(), expected: preview.map(|p| p.release.manifest.clone()),
            picture: preview.and_then(|p| p.thumbnail.clone()), _scratch: scratch, retry: false };
        self.try_archive(pending, None, validate)
    }

    /// Retry the same local copy. A rejected password returns the pending archive again.
    pub fn unlock(&self, pending: LockedArchive, password: &str,
        validate: impl FnOnce(&str, &Path) -> io::Result<()>) -> io::Result<String> {
        self.try_archive(pending, Some(password.as_bytes()), validate)
    }

    fn try_archive(&self, mut pending: LockedArchive, password: Option<&[u8]>,
        validate: impl FnOnce(&str, &Path) -> io::Result<()>) -> io::Result<String> {
        self.import_file(&pending, password, validate).map_err(|error| {
            if error.get_ref().is_some_and(|e| e.is::<PasswordError>()) {
                pending.retry = password.is_some();
                io::Error::new(io::ErrorKind::PermissionDenied, pending)
            } else { error }
        })
    }

    /// Reads the archive at `path`, reserves the world its manifest names, and
    /// installs it.
    fn import_file(
        &self,
        pending: &LockedArchive,
        password: Option<&[u8]>,
        validate: impl FnOnce(&str, &Path) -> io::Result<()>,
    ) -> io::Result<String> {
        let shared = &self.shared;
        let cancel = self.import_cancel();
        if cancel.load(Ordering::Relaxed) {
            return Err(cancelled());
        }
        let path = &pending.path;
        // A FIFO or device would block or never end.
        let file = fs::metadata(path)?;
        if !file.is_file() {
            return Err(invalid("the archive is not a file"));
        }
        let progress = self.import_progress();
        progress.set(Stage::Verifying, file.len(), file.len());
        let mut archive = archive::Archive::open_with(
            path,
            None,
            MAX_UNPACKED,
            password,
            &cancel,
            &|read| progress.bytes(read),
        )?;
        if cancel.load(Ordering::Relaxed) {
            return Err(cancelled());
        }
        let manifest = Manifest::parse(&archive.manifest_bytes(manifest::LIMIT)?)?;
        if let Some(expected) = &pending.expected {
            expected.verify(&manifest)?;
        }
        manifest.check_compatibility()?;
        let id = manifest.id.clone();
        if !shared.custom(&id) {
            return Err(invalid(format!("world.json: {id} is reserved")));
        }
        let (target, progress, cancel) = self.reserve(&id, file.len())?;
        // A panicking check must not leave the world busy forever.
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            import(
                &target,
                archive,
                |folder| {
                    if Manifest::read(folder)? != manifest {
                        return Err(invalid("world.json changed during import"));
                    }
                    validate(&id, folder)?;
                    // Keep the preview offline when the archive has no picture.
                    // An encrypted archive keeps the same preview through retries.
                    if let Some(bytes) = &pending.picture
                        && let Ok(mut file) = private_file(&folder.join(&manifest.thumbnail))
                    {
                        let _ = file.write_all(bytes);
                    }
                    Ok(())
                },
                &progress,
                &cancel,
            )
        }));
        let result = match outcome {
            Ok(result) => result,
            Err(panic) => {
                finish(
                    shared,
                    &target,
                    Work::Install,
                    Err(io::Error::other("the world check panicked")),
                );
                std::panic::resume_unwind(panic);
            }
        };
        // Password challenges belong to the open form, not the installed card.
        let status = if result.as_ref().is_err_and(|e| e.get_ref().is_some_and(|c| c.is::<PasswordError>())) {
            Ok(())
        } else {
            copy(&result)
        };
        finish(shared, &target, Work::Install, status);
        result.map(|()| id)
    }

    /// Marks the personal world `id` busy for an import of a `size`-byte zip.
    fn reserve(&self, id: &str, size: u64) -> io::Result<(Target, Arc<Progress>, Arc<AtomicBool>)> {
        let shared = &self.shared;
        let target = shared.target(id).expect("a personal world has a target");
        let mut jobs = shared.jobs();
        let job = jobs.entry(id.to_owned()).or_default();
        if job.busy {
            return Err(io::Error::new(io::ErrorKind::ResourceBusy, format!("{id} is already being installed or removed")));
        }
        if fs::symlink_metadata(target.folder()).is_ok() {
            let error = already_installed(&target.name);
            job.error = Some(error.to_string());
            job.remove_error = false;
            return Err(error);
        }
        let (progress, cancel) = (self.import_progress(), self.import_cancel());
        progress.set(Stage::Verifying, size, size);
        let now = shared.now();
        let disk = job.disk.filter(|disk| now.saturating_duration_since(disk.checked_at) < DISK_REFRESH_INTERVAL);
        *job = Job { busy: true, work: Some(Work::Install), progress: progress.clone(), cancel: cancel.clone(), disk, ..Job::default() };
        Ok((target, progress, cancel))
    }

    fn run(&self, id: &str, work: Work) {
        let stage = if work == Work::Remove { Stage::Removing } else { Stage::Checking };
        let mut jobs = self.shared.jobs();
        let job = jobs.entry(id.to_owned()).or_default();
        if job.busy {
            return;
        }
        let entry = self.shared.entry(id);
        let target = if work == Work::Remove || entry.is_some() { self.shared.target(id) } else { None };
        let Some(target) = target else {
            job.error = Some(format!("{id} is not in the world catalog"));
            job.remove_error = work == Work::Remove;
            return;
        };
        let progress = self.progress();
        let cancel = Arc::new(AtomicBool::new(false));
        progress.set(stage, 0, 0);
        let now = self.shared.now();
        let disk = job.disk.filter(|disk| now.saturating_duration_since(disk.checked_at) < DISK_REFRESH_INTERVAL);
        let (prior_error, prior_remove_error, prior_unpublished) = if work == Work::Refresh {
            (job.error.take(), job.remove_error, job.unpublished)
        } else {
            (None, false, false)
        };
        *job = Job {
            busy: true,
            work: Some(work),
            error: prior_error,
            remove_error: prior_remove_error,
            unpublished: prior_unpublished,
            progress: progress.clone(),
            cancel: cancel.clone(),
            disk,
            ..Job::default()
        };
        let shared = self.shared.clone();
        let started = std::thread::Builder::new().name(format!("world-install-{id}")).spawn(move || {
            let result = match (work, entry) {
                (Work::Refresh, Some(entry)) => shared.refresh(entry, &cancel),
                (Work::Install, Some(entry)) => install(&shared, entry, &progress, &cancel),
                (Work::Remove, _) => remove(&target.dir, &target.id),
                (_, None) => unreachable!("only removal runs without a catalog entry"),
            };
            finish(&shared, &target, work, result);
        });
        if let Err(error) = started {
            *job = if work == Work::Refresh {
                Job {
                    error: job.error.take(),
                    remove_error: job.remove_error,
                    unpublished: job.unpublished,
                    disk,
                    ..Job::default()
                }
            } else {
                Job {
                    error: Some(format!("could not start the world installer: {error}")),
                    remove_error: work == Work::Remove,
                    disk,
                    ..Job::default()
                }
            };
        }
    }
}

/// The same outcome, for recording while the original is returned.
fn copy(result: &io::Result<()>) -> io::Result<()> {
    match result {
        Ok(()) => Ok(()),
        Err(error) => Err(io::Error::new(error.kind(), error.to_string())),
    }
}

/// Ends `target`'s job with `result`, first removing the world if `remove`
/// was asked for meanwhile, then recording the post-job on-disk state.
fn finish(shared: &Shared, target: &Target, mut work: Work, mut result: io::Result<()>) {
    let mut disk = None;
    loop {
        {
            let mut jobs = shared.jobs();
            let job = jobs.entry(target.id.clone()).or_default();
            if job.remove_after {
                work = Work::Remove;
                job.work = Some(Work::Remove);
                job.remove_after = false;
                job.progress.set(Stage::Removing, 0, 0);
                disk = None;
                drop(jobs);
                result = remove(&target.dir, &target.id);
                continue;
            }
            if let Some(probed) = disk {
                let cancelled = job.cancel.load(Ordering::Relaxed);
                let (unpublished, error, remove_error) = match work {
                    Work::Refresh => {
                        let unpublished = if cancelled {
                            job.unpublished
                        } else {
                            result.as_ref().is_err_and(|err| {
                                err.get_ref().is_some_and(|cause| cause.is::<release::MissingAsset>())
                            })
                        };
                        (unpublished, job.error.take(), job.remove_error)
                    }
                    Work::Install if cancelled && result.is_err() => (false, None, false),
                    Work::Install | Work::Remove => {
                        let unpublished = result.as_ref().is_err_and(|err| {
                            err.get_ref().is_some_and(|cause| cause.is::<release::MissingAsset>())
                        });
                        let error = result.err().map(|error| error.to_string());
                        let remove_error = error.is_some() && work == Work::Remove;
                        (unpublished, error, remove_error)
                    }
                };
                *job = Job {
                    unpublished,
                    error,
                    remove_error,
                    disk: Some(probed),
                    ..Job::default()
                };
                return;
            }
        }
        disk = Some(probe_disk(shared, target, true));
    }
}

fn probe_disk(shared: &Shared, target: &Target, include_size: bool) -> DiskState {
    #[cfg(test)]
    shared.probes.fetch_add(1, Ordering::Relaxed);
    let folder = target.folder();
    let present = folder.is_dir();
    let installed = present && folder.join("init.lua").is_file();
    let size = (present && include_size).then(|| folder_size(&folder));
    DiskState { present, installed, size, checked_at: shared.now() }
}

/// GET a public HTTPS URL under this crate's download rules (`public`):
/// no proxy, no private hosts, checked redirects and a stall limit. For the
/// app's other verified downloads.
pub fn public_get(url: &str) -> io::Result<Box<dyn Read + Send>> {
    public::get(url)
}

/// Fails unless `url` is an HTTPS URL without credentials on a public host.
pub fn check_public_url(url: &str) -> io::Result<()> {
    public::check_url(url)
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn folder_size(path: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(path) else { return 0 };
    entries
        .flatten()
        .map(|entry| match entry.file_type() {
            Ok(kind) if kind.is_dir() => folder_size(&entry.path()),
            Ok(kind) if kind.is_file() => entry.metadata().map_or(0, |m| m.len()),
            _ => 0,
        })
        .sum()
}

/// `.<id>-<kind>-<n>` next to the destination, so moving it in is a rename.
fn scratch(worlds_dir: &Path, id: &str, kind: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    worlds_dir.join(format!(".{id}-{kind}-{}-{n}", std::process::id()))
}

fn remove_path(path: &Path) {
    let _ = match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(_) => Ok(()),
    };
}

/// The world a [`scratch`] name belongs to. Parsed from the right, so
/// `.a-b-import-1-0` belongs to `a-b`, never to `a`.
fn scratch_owner(name: &str) -> Option<&str> {
    let mut parts = name.strip_prefix('.')?.rsplitn(4, '-');
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    let (n, pid, kind, id) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    let known = ["download", "install", "import", "old", "remove"].contains(&kind);
    (digits(n) && digits(pid) && known).then_some(id)
}

fn remove_scratch(worlds_dir: &Path, id: &str) {
    let Ok(entries) = fs::read_dir(worlds_dir) else { return };
    for entry in entries.flatten() {
        if entry.file_name().to_str().and_then(scratch_owner) == Some(id) {
            remove_path(&entry.path());
        }
    }
}

/// Removes every hidden entry in `dir`: scratch from an interrupted import.
fn remove_hidden(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        if entry.file_name().to_str().is_some_and(|name| name.starts_with('.')) {
            remove_path(&entry.path());
        }
    }
}

/// An encrypted personal import. Dropping it releases any private download.
/// Obtain it with `io::Error::downcast::<LockedArchive>()`.
pub struct LockedArchive {
    path: PathBuf,
    expected: Option<Manifest>,
    picture: Option<Vec<u8>>,
    _scratch: Option<Scratch>,
    pub retry: bool,
}

impl std::fmt::Debug for LockedArchive {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("LockedArchive") }
}
impl std::fmt::Display for LockedArchive {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("ZIP password required or incorrect") }
}
impl std::error::Error for LockedArchive {}

#[derive(Debug)]
struct PasswordError;
impl std::fmt::Display for PasswordError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("ZIP password required or invalid data") }
}
impl std::error::Error for PasswordError {}
fn password_error() -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, PasswordError)
}

/// Removes its paths when dropped.
struct Scratch(Vec<PathBuf>);

impl Drop for Scratch {
    fn drop(&mut self) {
        for path in &self.0 {
            remove_path(path);
        }
    }
}

fn cancelled() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "cancelled")
}

/// Fails unless `needed` bytes (plus a margin) are free in `dir`.
fn ensure_space(dir: &Path, name: &str, needed: u64) -> io::Result<()> {
    let needed = needed.saturating_add(STORAGE_MARGIN);
    match storage::available(dir) {
        Some(free) if free < needed => Err(io::Error::new(
            io::ErrorKind::StorageFull,
            format!("{name} needs {} MB free; {} MB are available", needed >> 20, free >> 20),
        )),
        _ => Ok(()),
    }
}

fn install(shared: &Shared, entry: &Entry, progress: &Progress, cancel: &AtomicBool) -> io::Result<()> {
    let worlds_dir = &shared.worlds_dir;
    let release = shared.latest(entry)?;
    if cancel.load(Ordering::Relaxed) {
        return Err(cancelled());
    }
    fs::create_dir_all(worlds_dir)?;
    remove_scratch(worlds_dir, entry.id);
    ensure_space(worlds_dir, entry.name, release.size)?;
    let download = scratch(worlds_dir, entry.id, "download");
    let staging = scratch(worlds_dir, entry.id, "install");
    let _scratch = Scratch(vec![download.clone(), staging.clone()]);

    progress.set(Stage::Downloading, 0, release.size);
    let body = (shared.fetch)(&release.url)?;
    save_verified(body, &download, &release, progress, cancel)?;

    let mut archive = archive::Archive::open(&download, None, MAX_UNPACKED, cancel, &|read| progress.bytes(read))?;
    if cancel.load(Ordering::Relaxed) {
        return Err(cancelled());
    }
    let manifest = Manifest::parse_for(&archive.manifest_bytes(manifest::LIMIT)?, Some(entry.id))?;
    release.manifest.verify(&manifest)?;
    let source = staging.join(archive.root());
    let unpacked = archive.unpacked_bytes();
    ensure_space(worlds_dir, entry.name, unpacked)?;
    progress.set(Stage::Extracting, 0, unpacked);
    private_dir(&staging)?;
    archive.extract(&staging, cancel, &|written| progress.bytes(written))?;
    fs::remove_file(&download)?;
    if cancel.load(Ordering::Relaxed) {
        return Err(cancelled());
    }
    progress.set(Stage::Installing, unpacked, unpacked);
    let folder = worlds_dir.join(entry.id);
    if Manifest::read_for(&source, Some(entry.id))? != manifest {
        return Err(invalid("world.json changed during installation"));
    }
    let compatible = source.join("init.lua").is_file();
    if compatible || !folder.exists() {
        replace(&source, &folder, &scratch(worlds_dir, entry.id, "old"))?;
    }
    if !compatible {
        return Err(invalid("incompatible world: missing init.lua"));
    }
    Ok(())
}

/// A new folder only this app user can enter, never an existing path.
fn private_dir(path: &Path) -> io::Result<()> {
    #[allow(unused_mut)]
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)
}

/// Unpacks `archive` into private staging next to `target`, checks it with
/// `validate` and moves it to a new `<id>` folder.
fn import(
    target: &Target,
    archive: archive::Archive,
    validate: impl FnOnce(&Path) -> io::Result<()>,
    progress: &Progress,
    cancel: &AtomicBool,
) -> io::Result<()> {
    fs::create_dir_all(&target.dir)?;
    remove_scratch(&target.dir, &target.id);
    if cancel.load(Ordering::Relaxed) {
        return Err(cancelled());
    }
    let unpacked = archive.unpacked_bytes();
    ensure_space(&target.dir, &target.name, unpacked)?;
    let staging = scratch(&target.dir, &target.id, "import");
    let _scratch = Scratch(vec![staging.clone()]);
    progress.set(Stage::Extracting, 0, unpacked);
    private_dir(&staging)?;
    let world = staging.join(archive.root());
    archive.extract(&staging, cancel, &|written| progress.bytes(written))?;
    if !world.join("init.lua").is_file() {
        return Err(invalid("incompatible world: missing init.lua"));
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(cancelled());
    }
    progress.set(Stage::Installing, unpacked, unpacked);
    validate(&world)?;
    if cancel.load(Ordering::Relaxed) {
        return Err(cancelled());
    }
    rename_new(&world, &target.folder()).map_err(|error| match error.kind() {
        io::ErrorKind::AlreadyExists => already_installed(&target.name),
        _ => error,
    })
}

fn already_installed(name: &str) -> io::Error {
    io::Error::new(io::ErrorKind::AlreadyExists, format!("{name} is already installed; remove it first"))
}

/// Moves `from` to `to`, failing with `AlreadyExists` instead of replacing
/// anything already there.
fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    // Creating the folder claims `to` atomically. POSIX rename replaces only
    // an empty folder, so a world written there meanwhile is never replaced.
    #[cfg(unix)]
    {
        fs::create_dir(to)?;
        fs::rename(from, to).inspect_err(|_| {
            let _ = fs::remove_dir(to);
        })
    }
    // Windows rename never replaces an existing folder.
    #[cfg(not(unix))]
    {
        if fs::symlink_metadata(to).is_ok() {
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("{} exists", to.display())));
        }
        fs::rename(from, to)
    }
}

/// Streams `body` to `path`, stopping as soon as it exceeds the release's
/// size; then checks the size and SHA-256.
fn save_verified(
    mut body: Box<dyn Read + Send>,
    path: &Path,
    release: &Release,
    progress: &Progress,
    cancel: &AtomicBool,
) -> io::Result<()> {
    let mut file = fs::File::create_new(path)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 256 << 10];
    let mut total = 0u64;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(cancelled());
        }
        let read = match body.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        total += read as u64;
        if total > release.size {
            return Err(invalid(format!("world ZIP is larger than {} bytes", release.size)));
        }
        hash.update(&buffer[..read]);
        file.write_all(&buffer[..read])?;
        progress.bytes(total);
    }
    progress.set(Stage::Verifying, total, release.size);
    if total != release.size {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            format!("world ZIP stopped at {total} of {} bytes", release.size),
        ));
    }
    let actual: String = hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
    if actual != release.sha256 {
        return Err(invalid(format!("checksum mismatch for world ZIP (expected {}, got {actual})", release.sha256)));
    }
    file.sync_all()
}

/// Streams `body` to the new file `path` in `dir`, stopping past `max` bytes
/// or when `dir` runs low on space.
fn save_bounded(
    mut body: Box<dyn Read + Send>,
    path: &Path,
    max: u64,
    dir: &Path,
    progress: &Progress,
    cancel: &AtomicBool,
) -> io::Result<()> {
    if cancel.load(Ordering::Relaxed) {
        return Err(cancelled());
    }
    let name = "the download";
    ensure_space(dir, name, 0)?;
    let mut file = private_file(path)?;
    let mut buffer = vec![0; 256 << 10];
    let (mut total, mut checked) = (0u64, 0u64);
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(cancelled());
        }
        let read = match body.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        total += read as u64;
        if total > max {
            return Err(invalid(format!("the download is larger than {} MB", max >> 20)));
        }
        if total - checked >= SPACE_CHECK {
            ensure_space(dir, name, 0)?;
            checked = total;
        }
        file.write_all(&buffer[..read])?;
        progress.bytes(total);
    }
    file.sync_all()
}

/// A new file only this app user can read, never an existing path.
fn private_file(path: &Path) -> io::Result<fs::File> {
    #[allow(unused_mut)]
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

/// Moves `new` to `destination`, keeping the old copy until the move worked.
fn replace(new: &Path, destination: &Path, old: &Path) -> io::Result<()> {
    let had_old = match fs::rename(destination, old) {
        Ok(()) => true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(error),
    };
    if let Err(error) = fs::rename(new, destination) {
        if had_old {
            let _ = fs::rename(old, destination);
        }
        return Err(error);
    }
    if had_old {
        remove_path(old);
    }
    Ok(())
}

/// Moves `<id>` aside, then deletes it, so a half-deleted world never loads.
fn remove(worlds_dir: &Path, id: &str) -> io::Result<()> {
    let old = scratch(worlds_dir, id, "remove");
    match fs::rename(worlds_dir.join(id), &old) {
        Ok(()) => fs::remove_dir_all(&old),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}
