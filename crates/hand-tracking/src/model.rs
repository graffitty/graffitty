//! The hand model is a download, never part of the app.
//!
//! [`MANIFEST_URL`] names every file with its size and SHA-256. [`Store`]
//! downloads them into `<models_dir>/hand-gestures`, checks each one, and
//! checks them again on every [`Store::load`].
//!
//! - Every URL is public HTTPS (`graffitty_world_installer::public_get`).
//! - A failed or cancelled download leaves the installed model untouched.
//! - Hidden `.hand-gestures.*` scratch folders are removed at startup.
//! - [`Store::status`] is cheap enough to call every frame.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use url::Url;

/// The only address the app knows. It lists the files to fetch.
pub const MANIFEST_URL: &str = "https://cdn.graffitty.com/models/hand-gestures/model.json";
/// The manifest's `id` and the installed folder's name.
pub const ID: &str = "hand-gestures";
/// Palm detector: 192×192 RGB in, 2016 anchor boxes and scores out.
pub const PALM_FILE: &str = "hand_detector.onnx";
/// Hand landmarks: 224×224 RGB crop in; landmarks, presence, handedness and
/// world landmarks out.
pub const LANDMARK_FILE: &str = "hand_landmarks_detector.onnx";

const SCHEMA: u32 = 1;
const MANIFEST_FILE: &str = "model.json";
const MAX_MANIFEST: u64 = 64 << 10;
/// Both networks together are under 16 MB.
const MAX_FILE: u64 = 64 << 20;
const MAX_FILES: usize = 8;
const MAX_TEXT: usize = 80;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

/// One published file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct File {
    /// The name it is saved under: letters, digits, `.`, `_` and `-`.
    pub name: String,
    /// Absolute once parsed; model.json may give it relative to itself.
    pub url: String,
    pub size: u64,
    /// 64 lowercase hex digits.
    pub sha256: String,
}

/// A validated model.json.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub schema: u32,
    pub id: String,
    pub name: String,
    pub license: String,
    pub files: Vec<File>,
}

impl Manifest {
    /// Parses the model.json read from `url`.
    pub fn parse(body: &str, url: &str) -> io::Result<Self> {
        if body.len() as u64 > MAX_MANIFEST {
            return Err(invalid("model.json exceeds 64 KiB"));
        }
        graffitty_world_installer::check_public_url(url)?;
        let base = Url::parse(url).map_err(|_| invalid("invalid model.json URL"))?;
        let mut manifest: Self = serde_json::from_str(body).map_err(|e| invalid(format!("invalid model.json: {e}")))?;
        if manifest.schema != SCHEMA {
            return Err(invalid(format!("unsupported model.json schema {}", manifest.schema)));
        }
        if manifest.id != ID {
            return Err(invalid("model.json is for another model"));
        }
        for (field, text) in [("name", &manifest.name), ("license", &manifest.license)] {
            if text.trim().is_empty() || text.len() > MAX_TEXT || text.chars().any(char::is_control) {
                return Err(invalid(format!("invalid model.json {field}")));
            }
        }
        if manifest.files.is_empty() || manifest.files.len() > MAX_FILES {
            return Err(invalid("invalid model.json files"));
        }
        for index in 0..manifest.files.len() {
            let file = &manifest.files[index];
            if !file_name(&file.name) || manifest.files[..index].iter().any(|earlier| earlier.name == file.name) {
                return Err(invalid("invalid model.json file name"));
            }
            if file.url.trim().is_empty() || file.url.chars().any(char::is_control) {
                return Err(invalid("invalid model.json file URL"));
            }
            let target = base.join(&file.url).map_err(|_| invalid("invalid model.json file URL"))?;
            if target.fragment().is_some() {
                return Err(invalid("expected https URL without fragment"));
            }
            graffitty_world_installer::check_public_url(target.as_str())?;
            if !(1..=MAX_FILE).contains(&file.size) {
                return Err(invalid("invalid model.json file size"));
            }
            if file.sha256.len() != 64 || !file.sha256.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()) {
                return Err(invalid("invalid model.json file sha256"));
            }
            manifest.files[index].url = target.into();
        }
        for required in [PALM_FILE, LANDMARK_FILE] {
            if manifest.file(required).is_none() {
                return Err(invalid(format!("model.json lacks {required}")));
            }
        }
        Ok(manifest)
    }

    pub fn file(&self, name: &str) -> Option<&File> {
        self.files.iter().find(|file| file.name == name)
    }

    /// Bytes of every file together.
    pub fn download_size(&self) -> u64 {
        self.files.iter().map(|file| file.size).sum()
    }
}

/// A plain file name that cannot leave its folder or collide with ours.
fn file_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_TEXT
        && !name.starts_with('.')
        && name != MANIFEST_FILE
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// What the store's job is doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stage {
    #[default]
    Idle,
    /// Reading model.json.
    Checking,
    /// `bytes` of `total_bytes` received.
    Downloading,
    /// Moving the checked files into place.
    Installing,
    Removing,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    /// A checked download is in place.
    pub installed: bool,
    pub stage: Stage,
    pub bytes: u64,
    pub total_bytes: u64,
    /// From the latest model.json read, when one was.
    pub download_size: Option<u64>,
    /// Why the last download, check or removal failed.
    pub error: Option<String>,
}

impl Status {
    pub fn busy(&self) -> bool {
        self.stage != Stage::Idle
    }
}

/// The two networks, checked against the installed model.json.
#[derive(Debug)]
pub struct Model {
    pub palm: Vec<u8>,
    pub landmark: Vec<u8>,
}

type Fetch = dyn Fn(&str) -> io::Result<Box<dyn Read + Send>> + Send + Sync;

#[derive(Default)]
struct State {
    status: Status,
    running: bool,
}

struct Shared {
    dir: PathBuf,
    fetch: Box<Fetch>,
    state: Mutex<State>,
    cancel: AtomicBool,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn folder(&self) -> PathBuf {
        self.dir.join(ID)
    }

    fn scratch(&self, kind: &str) -> PathBuf {
        self.dir.join(format!(".{ID}.{kind}-{}", std::process::id()))
    }

    fn installed(&self) -> io::Result<Manifest> {
        let folder = self.folder();
        let manifest = Manifest::parse(&fs::read_to_string(folder.join(MANIFEST_FILE))?, MANIFEST_URL)?;
        for file in &manifest.files {
            if fs::metadata(folder.join(&file.name))?.len() != file.size {
                return Err(invalid(format!("{} has the wrong size", file.name)));
            }
        }
        Ok(manifest)
    }

    fn latest(&self) -> io::Result<Manifest> {
        let mut body = String::new();
        (self.fetch)(MANIFEST_URL)?.take(MAX_MANIFEST + 1).read_to_string(&mut body)?;
        Manifest::parse(&body, MANIFEST_URL)
    }

    fn cancelled(&self) -> io::Result<()> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        Ok(())
    }

    fn install(&self) -> io::Result<()> {
        let manifest = self.latest()?;
        let total = manifest.download_size();
        {
            let mut state = self.state();
            state.status.download_size = Some(total);
            state.status.stage = Stage::Downloading;
            state.status.total_bytes = total;
        }
        fs::create_dir_all(&self.dir)?;
        let scratch = self.scratch("download");
        remove_path(&scratch);
        fs::create_dir(&scratch)?;
        let result = self.fill(&scratch, &manifest).and_then(|()| {
            self.state().status.stage = Stage::Installing;
            let old = self.scratch("old");
            remove_path(&old);
            let folder = self.folder();
            let had_old = match fs::rename(&folder, &old) {
                Ok(()) => true,
                Err(error) if error.kind() == io::ErrorKind::NotFound => false,
                Err(error) => return Err(error),
            };
            if let Err(error) = fs::rename(&scratch, &folder) {
                if had_old {
                    let _ = fs::rename(&old, &folder);
                }
                return Err(error);
            }
            remove_path(&old);
            Ok(())
        });
        remove_path(&scratch);
        result
    }

    /// Downloads every file into `scratch`, each checked as it is saved.
    fn fill(&self, scratch: &Path, manifest: &Manifest) -> io::Result<()> {
        let mut done = 0;
        for file in &manifest.files {
            self.cancelled()?;
            let mut body = (self.fetch)(&file.url)?;
            let mut out = fs::File::create_new(scratch.join(&file.name))?;
            let mut hash = Sha256::new();
            let mut buffer = vec![0; 256 << 10];
            let mut total = 0u64;
            loop {
                self.cancelled()?;
                let read = match body.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(read) => read,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(error) => return Err(error),
                };
                total += read as u64;
                if total > file.size {
                    return Err(invalid(format!("{} is larger than {} bytes", file.name, file.size)));
                }
                hash.update(&buffer[..read]);
                out.write_all(&buffer[..read])?;
                self.state().status.bytes = done + total;
            }
            if total != file.size {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    format!("{} stopped at {total} of {} bytes", file.name, file.size),
                ));
            }
            if hex(&hash.finalize()) != file.sha256 {
                return Err(invalid(format!("checksum mismatch for {}", file.name)));
            }
            out.sync_all()?;
            done += total;
        }
        fs::write(scratch.join(MANIFEST_FILE), serde_json::to_vec_pretty(manifest)?)
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn remove_path(path: &Path) {
    let _ = if path.is_dir() { fs::remove_dir_all(path) } else { fs::remove_file(path) };
}

/// Use one `Store` per models folder.
#[derive(Clone)]
pub struct Store(Arc<Shared>);

impl Store {
    pub fn new(models_dir: PathBuf) -> Self {
        Self::with_fetch(models_dir, graffitty_world_installer::public_get)
    }

    /// A store that reads URLs through `fetch`, for tests.
    #[doc(hidden)]
    pub fn with_fetch(
        models_dir: PathBuf,
        fetch: impl Fn(&str) -> io::Result<Box<dyn Read + Send>> + Send + Sync + 'static,
    ) -> Self {
        // Scratch folders a crashed run left behind.
        for entry in fs::read_dir(&models_dir).into_iter().flatten().flatten() {
            if entry.file_name().to_string_lossy().starts_with(&format!(".{ID}.")) {
                remove_path(&entry.path());
            }
        }
        let shared = Shared { dir: models_dir, fetch: Box::new(fetch), state: Default::default(), cancel: Default::default() };
        let installed = shared.installed();
        {
            let mut state = shared.state();
            state.status.installed = installed.is_ok();
            // What Remove will free, before any model.json is read again.
            state.status.download_size = installed.ok().map(|manifest| manifest.download_size());
        }
        Self(Arc::new(shared))
    }

    pub fn status(&self) -> Status {
        self.0.state().status.clone()
    }

    /// Where the checked files are.
    pub fn folder(&self) -> PathBuf {
        self.0.folder()
    }

    fn run(&self, stage: Stage, job: impl FnOnce(&Shared) -> io::Result<()> + Send + 'static) {
        {
            let mut state = self.0.state();
            if state.running {
                return;
            }
            state.running = true;
            state.status.error = None;
            state.status.stage = stage;
            state.status.bytes = 0;
            state.status.total_bytes = 0;
        }
        self.0.cancel.store(false, Ordering::Relaxed);
        let shared = self.0.clone();
        let work = move || {
            let result = job(&shared);
            let installed = shared.installed().is_ok();
            let mut state = shared.state();
            state.running = false;
            state.status.stage = Stage::Idle;
            state.status.bytes = 0;
            state.status.total_bytes = 0;
            state.status.installed = installed;
            state.status.error = result.err().filter(|error| error.kind() != io::ErrorKind::Interrupted).map(|error| error.to_string());
        };
        if std::thread::Builder::new().name("hand-model".into()).spawn(work).is_err() {
            let mut state = self.0.state();
            state.running = false;
            state.status.stage = Stage::Idle;
            state.status.error = Some("could not start the download".into());
        }
    }

    /// Reads model.json for its download size. Nothing is saved.
    pub fn check(&self) {
        self.run(Stage::Checking, |shared| {
            let size = shared.latest()?.download_size();
            shared.state().status.download_size = Some(size);
            Ok(())
        });
    }

    /// Downloads and checks every file, then replaces the installed model.
    pub fn install(&self) {
        self.run(Stage::Checking, Shared::install);
    }

    /// Stops a running download. The installed model stays.
    pub fn cancel(&self) {
        self.0.cancel.store(true, Ordering::Relaxed);
    }

    pub fn remove(&self) {
        self.run(Stage::Removing, |shared| match fs::remove_dir_all(shared.folder()) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        });
    }

    /// Reads both networks, checking size and SHA-256 against the installed
    /// model.json, so a changed file never reaches the runtime.
    pub fn load(&self) -> io::Result<Model> {
        let manifest = self.0.installed()?;
        let read = |name: &str| -> io::Result<Vec<u8>> {
            let file = manifest.file(name).ok_or_else(|| invalid(format!("model.json lacks {name}")))?;
            let bytes = fs::read(self.0.folder().join(name))?;
            if bytes.len() as u64 != file.size || hex(&Sha256::digest(&bytes)) != file.sha256 {
                return Err(invalid(format!("{name} does not match its checksum")));
            }
            Ok(bytes)
        };
        Ok(Model { palm: read(PALM_FILE)?, landmark: read(LANDMARK_FILE)? })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::time::{Duration, Instant};

    const BASE: &str = "https://cdn.graffitty.com/models/hand-gestures/";

    fn entry(name: &str, bytes: &[u8]) -> serde_json::Value {
        serde_json::json!({"name": name, "url": name, "size": bytes.len(), "sha256": hex(&Sha256::digest(bytes))})
    }

    fn published(files: &[(&str, &[u8])]) -> String {
        let files: Vec<_> = files.iter().map(|(name, bytes)| entry(name, bytes)).collect();
        serde_json::json!({"schema": 1, "id": ID, "name": "MediaPipe Hand Landmarker", "license": "Apache-2.0", "files": files}).to_string()
    }

    const FILES: [(&str, &[u8]); 3] = [(PALM_FILE, b"palm-bytes"), (LANDMARK_FILE, b"landmark-bytes"), ("NOTICE", b"notice")];

    /// A store whose network is `pages` (URL → body).
    fn store(dir: &Path, pages: HashMap<String, Vec<u8>>) -> Store {
        Store::with_fetch(dir.to_path_buf(), move |url| {
            let body = pages.get(url).cloned().ok_or_else(|| io::Error::other("the server answered HTTP 404"))?;
            Ok(Box::new(io::Cursor::new(body)))
        })
    }

    fn site(manifest: String, files: &[(&str, &[u8])]) -> HashMap<String, Vec<u8>> {
        let mut pages: HashMap<_, _> = files.iter().map(|(name, bytes)| (format!("{BASE}{name}"), bytes.to_vec())).collect();
        pages.insert(MANIFEST_URL.into(), manifest.into_bytes());
        pages
    }

    fn settle(store: &Store) -> Status {
        let started = Instant::now();
        loop {
            let status = store.status();
            if !status.busy() {
                return status;
            }
            assert!(started.elapsed() < Duration::from_secs(10), "the job never ended");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// With the folder to publish in `GRAFFITTY_HAND_MODEL_DIR` (model.json
    /// and the files it lists): it installs as the app installs it from
    /// [`MANIFEST_URL`], and the tracker loads it. Skipped without one, as a
    /// clean checkout has no model.
    #[cfg(feature = "inference")]
    #[test]
    fn the_folder_to_publish_installs_and_tracks() {
        let Some(source) = std::env::var_os("GRAFFITTY_HAND_MODEL_DIR").map(PathBuf::from) else { return };
        let dir = tempfile::tempdir().unwrap();
        let store = Store::with_fetch(dir.path().join("models"), move |url| {
            let name = url.strip_prefix(BASE).ok_or_else(|| io::Error::other("outside the model folder"))?;
            Ok(Box::new(fs::File::open(source.join(name))?))
        });
        store.install();
        let status = settle(&store);
        assert_eq!((status.installed, status.error), (true, None));
        let model = store.load().unwrap();
        let mut tracker = crate::HandTracker::new(&model.palm, &model.landmark).unwrap();
        let rgb = vec![40u8; 320 * 240 * 3];
        let frame = crate::Frame { width: 320, height: 240, rgb: &rgb };
        for _ in 0..3 {
            assert!(tracker.process(&frame).unwrap().is_empty());
        }
    }

    #[test]
    fn a_manifest_resolves_relative_urls_and_totals_the_download() {
        let manifest = Manifest::parse(&published(&FILES), MANIFEST_URL).unwrap();
        assert_eq!(manifest.file(PALM_FILE).unwrap().url, format!("{BASE}{PALM_FILE}"));
        assert_eq!(manifest.download_size(), 30);
        // The saved copy, with absolute URLs, reads back the same.
        let saved = serde_json::to_string(&manifest).unwrap();
        assert_eq!(Manifest::parse(&saved, MANIFEST_URL).unwrap(), manifest);
    }

    #[test]
    fn a_manifest_is_refused_for_every_unsafe_or_obsolete_field() {
        let good: serde_json::Value = serde_json::from_str(&published(&FILES)).unwrap();
        let refused = |change: &dyn Fn(&mut serde_json::Value)| {
            let mut value = good.clone();
            change(&mut value);
            Manifest::parse(&value.to_string(), MANIFEST_URL).unwrap_err().to_string()
        };
        assert!(refused(&|v| v["schema"] = 2.into()).contains("schema"));
        assert!(refused(&|v| v["id"] = "other".into()).contains("another model"));
        assert!(refused(&|v| v["extra"] = 1.into()).contains("invalid model.json"));
        assert!(refused(&|v| v["license"] = "".into()).contains("license"));
        assert!(refused(&|v| v["files"][0]["name"] = "../x".into()).contains("file name"));
        assert!(refused(&|v| v["files"][0]["name"] = "model.json".into()).contains("file name"));
        assert!(refused(&|v| v["files"][2]["name"] = PALM_FILE.into()).contains("file name"));
        assert!(refused(&|v| v["files"][0]["url"] = "http://cdn.graffitty.com/x".into()).contains("HTTPS"));
        assert!(refused(&|v| v["files"][0]["url"] = "https://127.0.0.1/x".into()).contains("private"));
        assert!(refused(&|v| v["files"][0]["url"] = "x#part".into()).contains("fragment"));
        assert!(refused(&|v| v["files"][0]["size"] = 0.into()).contains("size"));
        assert!(refused(&|v| v["files"][0]["size"] = (MAX_FILE + 1).into()).contains("size"));
        assert!(refused(&|v| v["files"][0]["sha256"] = "AB".repeat(32).into()).contains("sha256"));
        assert!(refused(&|v| { v["files"].as_array_mut().unwrap().remove(1); }).contains(LANDMARK_FILE));
        assert!(Manifest::parse(&published(&FILES), "http://cdn.graffitty.com/model.json").is_err());
        assert!(Manifest::parse(&" ".repeat(MAX_MANIFEST as usize + 1), MANIFEST_URL).is_err());
    }

    #[test]
    fn a_download_is_checked_installed_loaded_and_removed() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(dir.path(), site(published(&FILES), &FILES));
        assert_eq!(store.status(), Status::default());
        assert!(store.load().is_err());

        store.check();
        let status = settle(&store);
        assert_eq!((status.installed, status.download_size, status.error), (false, Some(30), None));

        store.install();
        let status = settle(&store);
        assert_eq!((status.installed, status.error), (true, None));
        let model = store.load().unwrap();
        assert_eq!((model.palm.as_slice(), model.landmark.as_slice()), (&b"palm-bytes"[..], &b"landmark-bytes"[..]));
        assert_eq!(fs::read(store.folder().join("NOTICE")).unwrap(), b"notice");
        // Only the model folder remains.
        let names: Vec<_> = fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, [ID]);

        // Another store on the same folder sees it without the network.
        let again = Store::with_fetch(dir.path().to_path_buf(), |_| Err(io::Error::other("offline")));
        assert_eq!((again.status().installed, again.status().download_size), (true, Some(30)));

        // A file changed on disk is never loaded.
        fs::write(store.folder().join(PALM_FILE), b"palm-bytez").unwrap();
        assert!(store.load().unwrap_err().to_string().contains("checksum"));

        store.remove();
        let status = settle(&store);
        assert_eq!((status.installed, status.error), (false, None));
        assert!(!store.folder().exists());
    }

    #[test]
    fn a_bad_download_reports_why_and_keeps_the_installed_model() {
        let dir = tempfile::tempdir().unwrap();
        let good = store(dir.path(), site(published(&FILES), &FILES));
        good.install();
        assert!(settle(&good).installed);

        // The published bytes differ from model.json: wrong hash, too long, too short.
        for (served, reason) in [(&b"PALM-BYTES"[..], "checksum mismatch"), (b"palm-bytes-and-more", "larger than"), (b"palm", "stopped at")] {
            let mut pages = site(published(&FILES), &FILES);
            pages.insert(format!("{BASE}{PALM_FILE}"), served.to_vec());
            let bad = store(dir.path(), pages);
            bad.install();
            let status = settle(&bad);
            assert!(status.error.as_deref().is_some_and(|e| e.contains(reason)), "{status:?}");
            assert!(status.installed);
            assert_eq!(bad.load().unwrap().palm, b"palm-bytes");
        }

        // No model.json at all.
        let missing = store(dir.path(), HashMap::new());
        missing.install();
        assert!(settle(&missing).error.is_some_and(|e| e.contains("404")));
        let names: Vec<_> = fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, [ID], "scratch folders are removed");
    }

    #[test]
    fn a_cancelled_download_is_not_an_error_and_startup_clears_scratch() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join(format!(".{ID}.download-1"))).unwrap();
        let (entered, wait) = std::sync::mpsc::channel::<()>();
        let (release, held) = std::sync::mpsc::channel::<()>();
        let held = Mutex::new(held);
        let pages = site(published(&FILES), &FILES);
        let store = Store::with_fetch(dir.path().to_path_buf(), move |url| {
            if url.ends_with(PALM_FILE) {
                let _ = entered.send(());
                let _ = held.lock().unwrap().recv();
            }
            Ok(Box::new(io::Cursor::new(pages[url].clone())))
        });
        assert!(fs::read_dir(dir.path()).unwrap().next().is_none());
        store.install();
        wait.recv().unwrap();
        assert_eq!(store.status().stage, Stage::Downloading);
        store.cancel();
        release.send(()).unwrap();
        let status = settle(&store);
        assert_eq!((status.installed, status.error), (false, None));
        assert!(fs::read_dir(dir.path()).unwrap().next().is_none());
    }
}
