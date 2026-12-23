use super::*;
use flate2::{Compression, Crc};
use flate2::write::DeflateEncoder;
use std::sync::atomic::AtomicUsize;
use std::sync::mpsc;

const ID: &str = "demo";
/// The catalog world's published world.json.
const MANIFEST_URL: &str = "https://worlds.example.com/demo/world.json";
const VERSION: &str = "1.2.3";
/// Where that world.json's `dist` points.
const DOWNLOAD: &str = "https://worlds.example.com/demo/demo-1.2.3.zip";
/// Its default thumbnail, which the test hosts never have.
const THUMBNAIL: &str = "https://worlds.example.com/demo/thumbnail.jpg";

fn not_found() -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, "the server answered HTTP 404")
}

static DEMO: &[Entry] = &[Entry { id: ID, name: "Demo", manifest_url: MANIFEST_URL, download_bytes: 0 }];

/// The world.json a catalog zip carries: the published one without `dist`.
fn demo_manifest() -> String {
    serde_json::json!({"id": ID, "name": "Demo", "version": VERSION, "engines": {"graffitty": "*"}}).to_string()
}

struct Item {
    name: String,
    data: Vec<u8>,
    deflate: bool,
    /// Unix mode, or 0 for none.
    mode: u32,
    /// CRC override, to corrupt the archive.
    crc: Option<u32>,
}

fn file(name: &str, data: &[u8]) -> Item {
    Item { name: name.into(), data: data.into(), deflate: true, mode: 0o100_644, crc: None }
}

fn folder(name: &str) -> Item {
    Item { name: name.into(), data: Vec::new(), deflate: false, mode: 0o040_755, crc: None }
}

/// A catalog release zip: its world.json comes last, so the indexes of
/// init.lua (1) and the mesh (2) stay put.
fn world(extra: &[Item]) -> Vec<Item> {
    let mut items = vec![
        folder("demo/"),
        file("demo/init.lua", b"return {}"),
        file("demo/demo.mesh", &[7; 5000]),
        file("demo/camera.json", b"{}"),
        file("demo/world.json", demo_manifest().as_bytes()),
    ];
    items.extend(extra.iter().map(|item| Item { name: item.name.clone(), data: item.data.clone(), ..*item }));
    items
}

/// A zip like the release's: Unix host, no data descriptors.
fn zip(items: &[Item]) -> Vec<u8> {
    let (mut out, mut directory) = (Vec::new(), Vec::new());
    for item in items {
        let packed = if item.deflate {
            let mut encoder = DeflateEncoder::new(Vec::new(), Compression::fast());
            encoder.write_all(&item.data).unwrap();
            encoder.finish().unwrap()
        } else {
            item.data.clone()
        };
        let mut crc = Crc::new();
        crc.update(&item.data);
        let crc = item.crc.unwrap_or(crc.sum());
        let method: u16 = if item.deflate { 8 } else { 0 };
        let offset = out.len() as u32;
        let name = item.name.as_bytes();
        for part in [&0x0403_4b50u32.to_le_bytes()[..], &20u16.to_le_bytes(), &0u16.to_le_bytes(), &method.to_le_bytes(), &[0; 4]] {
            out.extend_from_slice(part);
        }
        for value in [crc, packed.len() as u32, item.data.len() as u32] {
            out.extend_from_slice(&value.to_le_bytes());
        }
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name);
        out.extend_from_slice(&packed);

        directory.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        directory.extend_from_slice(&[20, 3]);
        for value in [20u16, 0, method, 0, 0] {
            directory.extend_from_slice(&value.to_le_bytes());
        }
        for value in [crc, packed.len() as u32, item.data.len() as u32] {
            directory.extend_from_slice(&value.to_le_bytes());
        }
        for value in [name.len() as u16, 0, 0, 0, 0] {
            directory.extend_from_slice(&value.to_le_bytes());
        }
        directory.extend_from_slice(&(item.mode << 16).to_le_bytes());
        directory.extend_from_slice(&offset.to_le_bytes());
        directory.extend_from_slice(name);
    }
    let start = out.len() as u32;
    out.extend_from_slice(&directory);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    for value in [0u16, 0, items.len() as u16, items.len() as u16] {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out.extend_from_slice(&(directory.len() as u32).to_le_bytes());
    out.extend_from_slice(&start.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The catalog world's published world.json for `archive`, edited by `edit`.
fn metadata(archive: &[u8], edit: impl FnOnce(&mut serde_json::Value)) -> String {
    published(&demo_manifest(), DOWNLOAD, archive, edit)
}

/// `manifest` published with a `dist` for `archive` at `url`, edited by `edit`.
fn published(manifest: &str, url: &str, archive: &[u8], edit: impl FnOnce(&mut serde_json::Value)) -> String {
    let mut release: serde_json::Value = serde_json::from_str(manifest).unwrap();
    release["dist"] = serde_json::json!({"url": url, "size": archive.len(), "sha256": sha256(archive)});
    edit(&mut release);
    release.to_string()
}

fn unpacked(items: &[Item]) -> u64 {
    items.iter().map(|item| item.data.len() as u64).sum()
}

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn temp() -> Dir {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!("gft-world-installer-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    Dir(dir)
}

/// Serves `data`, waiting for `release` once `gate_at` bytes were read.
struct Gated {
    data: Vec<u8>,
    at: usize,
    gate_at: usize,
    release: Option<mpsc::Receiver<()>>,
}

impl Read for Gated {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.at == self.gate_at
            && let Some(release) = self.release.take()
        {
            let _ = release.recv();
        }
        let stop = if self.at < self.gate_at { self.gate_at } else { self.data.len() };
        let count = buffer.len().min(stop - self.at);
        buffer[..count].copy_from_slice(&self.data[self.at..self.at + count]);
        self.at += count;
        Ok(count)
    }
}

/// Where a test server pauses.
#[derive(Clone, Copy, PartialEq)]
enum Gate {
    None,
    Metadata,
    HalfDownload,
}

/// A world host serving `metadata` as the catalog's world.json and `archive` as its download.
struct Server {
    installer: Installer,
    downloads: Arc<AtomicUsize>,
    release: mpsc::Sender<()>,
}

fn serve(worlds: PathBuf, metadata: String, archive: Vec<u8>, gate: Gate) -> Server {
    let downloads = Arc::new(AtomicUsize::new(0));
    let (release, wait) = mpsc::channel();
    let wait = Mutex::new(Some(wait));
    let counted = downloads.clone();
    let installer = Installer::with_source(worlds, DEMO, Box::new(move |url: &str| {
        let (data, gated) = match url {
            MANIFEST_URL => (metadata.clone().into_bytes(), gate == Gate::Metadata),
            DOWNLOAD => {
                counted.fetch_add(1, Ordering::Relaxed);
                (archive.clone(), gate == Gate::HalfDownload)
            }
            // A refresh may look for the thumbnail; it never blocks a release.
            THUMBNAIL => return Err(not_found()),
            _ => panic!("unexpected URL {url}"),
        };
        let gate_at = match gate {
            Gate::HalfDownload => data.len() / 2,
            _ => 0,
        };
        let release = if gated { wait.lock().unwrap().take() } else { None };
        Ok(Box::new(Gated { data, at: 0, gate_at, release }) as Box<dyn Read + Send>)
    }));
    Server { installer, downloads, release }
}

fn installer(worlds: PathBuf, archive: Vec<u8>) -> Installer {
    serve(worlds, metadata(&archive, |_| {}), archive, Gate::None).installer
}

fn settle(installer: &Installer, id: &str) -> Status {
    settle_with_timeout(installer, id, Duration::from_secs(20))
}

fn settle_with_timeout(installer: &Installer, id: &str, timeout: Duration) -> Status {
    let deadline = Instant::now() + timeout;
    loop {
        let status = installer.status(id);
        if !status.busy {
            return status;
        }
        assert!(Instant::now() < deadline, "{id} stayed busy");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn wait_until(installer: &Installer, done: impl Fn(Status) -> bool) -> Status {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let status = installer.status(ID);
        if done(status) {
            return status;
        }
        assert!(Instant::now() < deadline, "never reached: {status:?}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Stages in the order they began.
fn stages(installer: &Installer) -> Vec<Stage> {
    let mut stages: Vec<Stage> = installer.shared.log.lock().unwrap().iter().map(|counts| counts.0).collect();
    stages.dedup();
    stages
}

/// The last counts logged in `stage`.
fn last_in(installer: &Installer, stage: Stage) -> (u64, u64) {
    let log = installer.shared.log.lock().unwrap();
    let (_, bytes, total) = log.iter().rev().find(|counts| counts.0 == stage).copied().unwrap();
    (bytes, total)
}

/// Every name in `dir`, hidden scratch included.
fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

fn plant_previous(worlds: &Path) {
    fs::create_dir_all(worlds.join("demo")).unwrap();
    for name in ["demo/init.lua", "demo/demo.mesh", "demo/camera.json"] {
        fs::write(worlds.join(name), b"previous").unwrap();
    }
}

#[test]
fn the_catalog_lists_only_bistro_without_guessed_release_data() {
    let [bistro] = CATALOG else { panic!("Bistro is the only catalog world") };
    assert_eq!((bistro.id, bistro.name, bistro.download_bytes), ("bistro", "Bistro", 0));
    assert_eq!(bistro.manifest_url, "https://cdn.graffitty.com/worlds/bistro/world.json");
}

#[test]
fn an_install_runs_every_stage_and_leaves_no_scratch() {
    let root = temp();
    let worlds = root.0.join("worlds");
    let items = world(&[file("demo/LICENSE.txt", b"license"), folder("demo/textures/"), file("demo/textures/a.png", &[1; 300])]);
    let archive = zip(&items);
    let size = archive.len() as u64;
    let installer = installer(worlds.clone(), archive.clone());
    assert_eq!(installer.status(ID), Status::default());
    assert_eq!(installer.entry(ID).unwrap().download_bytes, 0);
    installer.install(ID);
    let status = settle(&installer, ID);
    assert_eq!(installer.last_error(ID), None);
    let total = unpacked(&items);
    // The world's own world.json is the version record: nothing is added.
    assert_eq!(installer.installed_version(ID).as_deref(), Some(VERSION));
    assert_eq!(offline(worlds.clone()).installed_version(ID).as_deref(), Some(VERSION));
    assert_eq!(status, Status { installed: true, stage: Stage::Idle, bytes: total, total_bytes: total, busy: false, unpublished: false, incompatible: false, error: false });
    assert_eq!(stages(&installer), [Stage::Checking, Stage::Downloading, Stage::Verifying, Stage::Extracting, Stage::Installing]);
    assert_eq!(last_in(&installer, Stage::Downloading), (size, size));
    assert_eq!(last_in(&installer, Stage::Verifying), (size, size));
    assert_eq!(last_in(&installer, Stage::Extracting), (total, total));
    assert_eq!(last_in(&installer, Stage::Installing), (total, total));
    assert_eq!(installer.entry(ID).unwrap().download_bytes, size);
    let release = installer.release(ID).unwrap();
    assert_eq!((release.size, release.sha256.as_str(), release.url.as_str()), (size, sha256(&archive).as_str(), DOWNLOAD));
    assert_eq!(release.manifest, Manifest::parse(demo_manifest().as_bytes()).unwrap());
    assert_eq!(release.thumbnail_url, "https://worlds.example.com/demo/thumbnail.jpg");
    assert_eq!(fs::read(worlds.join("demo/textures/a.png")).unwrap(), [1; 300]);
    assert_eq!(fs::read(worlds.join("demo/world.json")).unwrap(), demo_manifest().as_bytes());
    assert_eq!(names(&worlds), ["demo"]);
}

#[test]
fn retry_after_a_failed_fresh_install_installs_the_world() {
    let root = temp();
    let worlds = root.0.join("worlds");
    let items = world(&[]);
    let archive = zip(&items);
    let metadata = metadata(&archive, |_| {});
    let attempts = Arc::new(AtomicUsize::new(0));
    let counted = attempts.clone();
    let installer = Installer::with_source(worlds.clone(), DEMO, Box::new(move |url: &str| {
        let data = match url {
            MANIFEST_URL => metadata.clone().into_bytes(),
            DOWNLOAD if counted.fetch_add(1, Ordering::Relaxed) == 0 => {
                return Err(io::Error::other("network down"));
            }
            DOWNLOAD => archive.clone(),
            THUMBNAIL => return Err(not_found()),
            _ => panic!("unexpected URL {url}"),
        };
        Ok(Box::new(io::Cursor::new(data)) as Box<dyn Read + Send>)
    }));
    installer.install(ID);
    let failed = settle(&installer, ID);
    assert!(failed.error && !failed.installed && !failed.incompatible, "{failed:?}");
    assert!(!worlds.join(ID).exists());

    installer.install(ID);
    let total = unpacked(&items);
    let status = settle(&installer, ID);
    assert_eq!(installer.last_error(ID), None);
    assert_eq!((status.installed, status.error, status.bytes, status.total_bytes), (true, false, total, total));
    assert_eq!(attempts.load(Ordering::Relaxed), 2);
    assert_eq!(names(&worlds), ["demo"]);
}

#[test]
fn checking_and_downloading_report_their_counts() {
    let root = temp();
    let items = world(&[]);
    let archive = zip(&items);
    let size = archive.len() as u64;
    let server = serve(root.0.join("worlds"), metadata(&archive, |_| {}), archive, Gate::Metadata);
    server.installer.install(ID);
    let checking = wait_until(&server.installer, |status| status.busy);
    assert_eq!(checking, Status { stage: Stage::Checking, busy: true, ..Status::default() });
    server.release.send(()).unwrap();
    assert!(settle(&server.installer, ID).installed);

    let root = temp();
    let archive = zip(&items);
    let server = serve(root.0.join("worlds"), metadata(&archive, |_| {}), archive, Gate::HalfDownload);
    server.installer.install(ID);
    let half = size / 2;
    let downloading = wait_until(&server.installer, |status| status.bytes == half);
    assert_eq!(downloading, Status { installed: false, stage: Stage::Downloading, bytes: half, total_bytes: size, busy: true, unpublished: false, incompatible: false, error: false });
    server.installer.install(ID);
    server.release.send(()).unwrap();
    assert!(settle(&server.installer, ID).installed);
    assert_eq!(server.downloads.load(Ordering::Relaxed), 1, "an install while busy is ignored");
}

#[test]
fn streamed_progress_advances_with_each_stages_own_total() {
    let root = temp();
    let mut items = world(&[]);
    items[2].data = vec![7; 600_000];
    items[2].deflate = false;
    let archive = zip(&items);
    let packed = archive.len() as u64;
    let total = unpacked(&items);
    assert_ne!(packed, total);
    let installer = installer(root.0.join("worlds"), archive);
    installer.install(ID);
    assert!(settle(&installer, ID).installed);

    let log = installer.shared.log.lock().unwrap();
    for (stage, expected) in [(Stage::Downloading, packed), (Stage::Extracting, total)] {
        let samples: Vec<_> = log.iter().filter(|(s, _, _)| *s == stage).copied().collect();
        assert_eq!(samples.first(), Some(&(stage, 0, expected)));
        assert_eq!(samples.last(), Some(&(stage, expected, expected)));
        assert!(samples.iter().all(|&(_, done, limit)| limit == expected && done <= limit));
        assert!(samples.windows(2).all(|pair| pair[0].1 <= pair[1].1));
        // A large mesh needs progress inside the file, even with no other large assets.
        assert!(samples.iter().any(|&(_, done, _)| (100_000..500_000).contains(&done)));
    }
}

#[test]
fn cancelling_while_checking_never_starts_the_download() {
    let root = temp();
    let worlds = root.0.join("worlds");
    let archive = zip(&world(&[]));
    let server = serve(worlds.clone(), metadata(&archive, |_| {}), archive, Gate::Metadata);
    server.installer.install(ID);
    assert_eq!(server.installer.status(ID).stage, Stage::Checking);
    server.installer.remove(ID);
    server.release.send(()).unwrap();
    assert_eq!(settle(&server.installer, ID), Status::default());
    assert_eq!(server.downloads.load(Ordering::Relaxed), 0);
    assert_eq!(stages(&server.installer), [Stage::Checking, Stage::Removing]);
    assert!(!worlds.exists() || names(&worlds).is_empty());
}

#[test]
fn cancelling_inside_a_mesh_stops_before_the_next_chunk() {
    let root = temp();
    let mut items = world(&[]);
    items[2].data = vec![7; 600_000];
    let path = root.0.join("release.zip");
    fs::write(&path, zip(&items)).unwrap();
    let archive = archive::Archive::open(&path, Some(ID), MAX_UNPACKED, &AtomicBool::new(false), &|_| {}).unwrap();
    let cancel = AtomicBool::new(false);
    let script = items[1].data.len() as u64;
    let stopped = std::cell::Cell::new(0);
    let error = archive.extract(&root.0, &cancel, &|done| {
        if done > script {
            assert!(!cancel.swap(true, Ordering::Relaxed), "wrote after cancellation");
            stopped.set(done - script);
        }
    }).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Interrupted);
    assert!((1..items[2].data.len() as u64).contains(&stopped.get()));
    assert_eq!(fs::metadata(root.0.join("demo/demo.mesh")).unwrap().len(), stopped.get());
    assert!(!root.0.join("demo/camera.json").exists());
}

#[test]
fn failed_extraction_keeps_the_previous_install_and_cleans_up_staging() {
    let root = temp();
    let worlds = root.0.join("worlds");
    plant_previous(&worlds);
    // All required files have been staged by the time this last entry fails.
    let broken = Item { crc: Some(0), ..file("demo/assets/last.png", b"bad crc") };
    let items = world(&[broken]);
    let installer = installer(worlds.clone(), zip(&items));
    let previous = installer.status(ID);
    installer.install(ID);
    assert_eq!(settle(&installer, ID), Status { error: true, ..previous });
    assert!(installer.last_error(ID).unwrap().contains("last.png"));
    assert_eq!(stages(&installer), [Stage::Checking, Stage::Downloading, Stage::Verifying, Stage::Extracting]);
    assert_eq!(last_in(&installer, Stage::Extracting), (unpacked(&items), unpacked(&items)));
    assert_eq!(names(&worlds), [ID]);
    assert_eq!(names(&worlds.join(ID)), ["camera.json", "demo.mesh", "init.lua"]);
    for name in ["demo/init.lua", "demo/camera.json", "demo/demo.mesh"] {
        assert_eq!(fs::read(worlds.join(name)).unwrap(), b"previous");
    }
}

#[test]
fn a_reinstall_replaces_the_whole_folder() {
    let root = temp();
    let worlds = root.0.join("worlds");
    plant_previous(&worlds);
    fs::write(worlds.join("demo/stale.txt"), b"old").unwrap();
    let installer = installer(worlds.clone(), zip(&world(&[])));
    installer.install(ID);
    assert!(settle(&installer, ID).installed);
    assert_eq!(names(&worlds.join("demo")), ["camera.json", "demo.mesh", "init.lua", "world.json"]);
    assert_eq!(names(&worlds), ["demo"]);
}

#[test]
fn refresh_reads_the_download_size_without_installing() {
    let root = temp();
    let archive = zip(&world(&[]));
    let server = serve(root.0.join("worlds"), metadata(&archive, |_| {}), archive.clone(), Gate::None);
    server.installer.refresh(ID);
    assert_eq!(settle(&server.installer, ID), Status::default());
    assert_eq!(stages(&server.installer), [Stage::Checking]);
    assert_eq!(server.installer.entry(ID).unwrap().download_bytes, archive.len() as u64);
    assert_eq!(server.downloads.load(Ordering::Relaxed), 0);
}

#[test]
fn opening_the_catalog_is_never_a_failed_install() {
    let root = temp();
    let archive = zip(&world(&[]));
    // A world.json published before its download: no `dist` yet.
    let server = serve(root.0.join("worlds"), metadata(&archive, |r| drop(r.as_object_mut().unwrap().remove("dist"))), archive, Gate::None);
    server.installer.refresh(ID);
    assert_eq!(settle(&server.installer, ID), Status { unpublished: true, ..Status::default() });
    server.installer.install(ID);
    assert_eq!(settle(&server.installer, ID), Status { unpublished: true, error: true, ..Status::default() });
    assert_eq!(server.downloads.load(Ordering::Relaxed), 0);
}

#[test]
fn unusable_release_metadata_downloads_nothing() {
    type Edit = fn(&mut serde_json::Value);
    let cases: Vec<(Edit, &str)> = vec![
        (|r| r["dist"]["sha256"] = serde_json::Value::Null, "sha256"),
        (|r| drop(r["dist"].as_object_mut().unwrap().remove("sha256")), "sha256"),
        (|r| r["dist"]["sha256"] = format!("sha256:{}", "a".repeat(64)).into(), "sha256"),
        (|r| r["dist"]["sha256"] = "A".repeat(64).into(), "sha256"),
        (|r| r["dist"]["sha256"] = "a".repeat(63).into(), "sha256"),
        (|r| r["dist"]["size"] = 0.into(), "size"),
        (|r| r["dist"]["size"] = "5".into(), "size"),
        (|r| drop(r["dist"].as_object_mut().unwrap().remove("size")), "size"),
        (|r| drop(r["dist"].as_object_mut().unwrap().remove("url")), "url"),
        (|r| r["dist"]["url"] = "http://worlds.example.com/demo/demo-1.2.3.zip".into(), "https"),
        (|r| r["dist"] = "https://worlds.example.com/demo/demo-1.2.3.zip".into(), "dist"),
        // The published world.json must describe this catalog world.
        (|r| r["id"] = "other".into(), "id"),
        (|r| r["version"] = "1.2".into(), "version"),
        (|r| drop(r.as_object_mut().unwrap().remove("name")), "name"),
        (|r| drop(r.as_object_mut().unwrap().remove("engines")), "engines"),
        (|r| r["engines"]["graffitty"] = ">999.0.0".into(), "incompatible"),
    ];
    let archive = zip(&world(&[]));
    for (edit, expected) in cases {
        let root = temp();
        let server = serve(root.0.join("worlds"), metadata(&archive, edit), archive.clone(), Gate::None);
        server.installer.install(ID);
        let status = settle(&server.installer, ID);
        let error = server.installer.last_error(ID).unwrap_or_default();
        assert!(status.error && status.stage == Stage::Idle && !status.installed, "{expected}: {status:?}");
        assert!(error.to_lowercase().contains(expected), "{expected}: {error}");
        assert_eq!(server.downloads.load(Ordering::Relaxed), 0, "{expected}");
        assert_eq!(server.installer.entry(ID).unwrap().download_bytes, 0, "{expected}");
        assert!(server.installer.release(ID).is_none(), "{expected}");
    }
    let root = temp();
    let server = serve(root.0.join("worlds"), "<html>".into(), archive, Gate::None);
    server.installer.install(ID);
    assert!(settle(&server.installer, ID).error);
    assert!(server.installer.last_error(ID).unwrap().contains("world.json"));
    assert_eq!(server.downloads.load(Ordering::Relaxed), 0);
}

#[test]
fn a_published_world_json_without_dist_is_a_missing_asset() {
    let body = metadata(&zip(&world(&[])), |r| drop(r.as_object_mut().unwrap().remove("dist")));
    let error = Release::parse(&body, MANIFEST_URL, Some(ID)).unwrap_err();
    assert!(error.get_ref().is_some_and(|inner| inner.is::<release::MissingAsset>()), "{error:?}");
    // Anything else wrong is not a missing asset: the catalog shows an error.
    let body = metadata(&zip(&world(&[])), |r| r["dist"]["size"] = 0.into());
    let error = Release::parse(&body, MANIFEST_URL, Some(ID)).unwrap_err();
    assert!(!error.get_ref().is_some_and(|inner| inner.is::<release::MissingAsset>()), "{error:?}");
}

#[test]
fn the_thumbnail_is_beside_the_published_world_json_unless_given() {
    let archive = zip(&world(&[]));
    for (thumbnail, expected) in [
        (None, "https://worlds.example.com/demo/thumbnail.jpg"),
        (Some("cover.png"), "https://worlds.example.com/demo/cover.png"),
        (Some("https://cdn.example.com/demo/cover.webp"), "https://cdn.example.com/demo/cover.webp"),
    ] {
        let body = metadata(&archive, |r| if let Some(thumbnail) = thumbnail { r["thumbnail"] = thumbnail.into() });
        let release = Release::parse(&body, MANIFEST_URL, Some(ID)).unwrap();
        assert_eq!(release.thumbnail_url, expected, "{thumbnail:?}");
        assert_eq!((release.manifest.id.as_str(), release.manifest.name.as_str(), release.manifest.version.as_str()), (ID, "Demo", VERSION));
        assert_eq!((release.size, release.url.as_str()), (archive.len() as u64, DOWNLOAD));
    }
    // A catalog world.json names its own world; any other id is refused.
    let body = metadata(&archive, |r| r["id"] = "harbor".into());
    assert_eq!(Release::parse(&body, MANIFEST_URL, Some(ID)).unwrap_err().kind(), io::ErrorKind::InvalidData);
}

#[test]
fn a_download_that_does_not_match_the_metadata_installs_nothing() {
    let archive = zip(&world(&[]));
    let mut tampered = archive.clone();
    *tampered.last_mut().unwrap() ^= 1;
    let mut longer = archive.clone();
    longer.push(0);
    for (served, expected) in [(tampered, "checksum mismatch"), (archive[..archive.len() - 1].to_vec(), "stopped at"), (longer, "larger than")] {
        let root = temp();
        let worlds = root.0.join("worlds");
        plant_previous(&worlds);
        let installer = serve(worlds.clone(), metadata(&archive, |_| {}), served, Gate::None).installer;
        installer.install(ID);
        let status = settle(&installer, ID);
        assert!(status.error && status.installed, "{expected}: the previous copy stays");
        assert!(installer.last_error(ID).unwrap().contains(expected));
        assert_eq!(fs::read(worlds.join("demo/demo.mesh")).unwrap(), b"previous");
        assert_eq!(names(&worlds), ["demo"]);
    }
}

#[test]
fn a_catalog_zip_must_carry_the_published_world_json() {
    let edited = |edit: fn(&mut serde_json::Value)| {
        let mut manifest: serde_json::Value = serde_json::from_str(&demo_manifest()).unwrap();
        edit(&mut manifest);
        manifest.to_string()
    };
    let without_manifest: Vec<Item> = world(&[]).into_iter().filter(|item| item.name != "demo/world.json").collect();
    let mut cases: Vec<(Vec<Item>, &str)> = vec![(without_manifest, "world.json")];
    for edit in [
        (|m: &mut serde_json::Value| m["id"] = "other".into()) as fn(&mut serde_json::Value),
        |m| m["name"] = "Other".into(),
        |m| m["version"] = "1.2.4".into(),
        |m| m["engines"]["graffitty"] = ">=0.0.1".into(),
    ] {
        let mut items = world(&[]);
        items[4].data = edited(edit).into_bytes();
        cases.push((items, "world.json"));
    }
    for (items, expected) in cases {
        let root = temp();
        let worlds = root.0.join("worlds");
        plant_previous(&worlds);
        let installer = installer(worlds.clone(), zip(&items));
        installer.install(ID);
        let status = settle(&installer, ID);
        let error = installer.last_error(ID).unwrap_or_default();
        assert!(status.error && status.installed, "{expected}: the previous copy stays: {status:?}");
        assert!(error.contains(expected), "{expected}: {error}");
        assert_eq!(fs::read(worlds.join("demo/init.lua")).unwrap(), b"previous");
        assert_eq!(names(&worlds), ["demo"], "scratch is removed");
        assert_eq!(installer.installed_version(ID), None, "the previous copy has no world.json");
    }
}

#[test]
fn the_installed_version_is_the_worlds_own_world_json() {
    let root = temp();
    let worlds = root.0.join("worlds");
    plant_previous(&worlds);
    // An older install's release marker is not a version record.
    fs::write(worlds.join("demo/.graffitty-release"), b"v9.9.9").unwrap();
    assert_eq!(offline(worlds.clone()).installed_version(ID), None);
    fs::write(worlds.join("demo/world.json"), demo_manifest()).unwrap();
    assert_eq!(offline(worlds.clone()).installed_version(ID).as_deref(), Some(VERSION));
    // One that names another world, or is unreadable, has no version.
    fs::write(worlds.join("demo/world.json"), manifest("harbor")).unwrap();
    assert_eq!(offline(worlds.clone()).installed_version(ID), None);
    fs::write(worlds.join("demo/world.json"), b"{").unwrap();
    assert_eq!(offline(worlds.clone()).installed_version(ID), None);
    assert_eq!(offline(worlds).installed_version("harbor"), None, "only catalog worlds");
}

#[test]
fn a_catalog_zip_may_use_any_safe_wrapper_folder() {
    // tools/pack_world.py wraps the world in `<id>-<version>/`.
    for wrapper in ["demo-1.2.3", "demo", "release", "harbor"] {
        let root = temp();
        let worlds = root.0.join("worlds");
        let items: Vec<Item> = world(&[])
            .into_iter()
            .map(|item| Item { name: item.name.replacen("demo/", &format!("{wrapper}/"), 1), ..item })
            .collect();
        let installer = installer(worlds.clone(), zip(&items));
        installer.install(ID);
        let status = settle(&installer, ID);
        assert_eq!(installer.last_error(ID), None, "{wrapper}");
        assert!(status.installed, "{wrapper}: {status:?}");
        assert_eq!(names(&worlds), [ID], "{wrapper}: installed under the id, never the wrapper");
        assert_eq!(names(&worlds.join(ID)), ["camera.json", "demo.mesh", "init.lua", "world.json"], "{wrapper}");
    }
}

/// `{"id", "name", "entry"}` presets as JSON.
fn presets(list: &[(&str, &str, &str)]) -> serde_json::Value {
    list.iter().map(|(id, name, entry)| serde_json::json!({"id": id, "name": name, "entry": entry})).collect()
}

#[test]
fn presets_are_listed_in_order_with_the_first_as_default() {
    let root = temp();
    let listed = presets(&[("night", "Night", "init.lua"), ("day", "Day", "day.lua"), ("rain-2", "Rain 2", "rain_2.v1.lua")]);
    let json = manifest_with(|m| m["presets"] = listed);
    let extra = [file(&format!("{WRAPPER}/day.lua"), b"return {}"), file(&format!("{WRAPPER}/rain_2.v1.lua"), b"return {}")];
    let installer = offline(root.0.join("worlds"));
    installer.import_zip(&local_zip(&root, &zip(&personal_items(WRAPPER, &json, &extra))), |_, _| Ok(())).unwrap();
    let manifest = installer.manifest("harbor").unwrap();
    let listed: Vec<_> = manifest.presets.iter().map(|p| (p.id.as_str(), p.name.as_str(), p.entry.as_str())).collect();
    assert_eq!(listed, [("night", "Night", "init.lua"), ("day", "Day", "day.lua"), ("rain-2", "Rain 2", "rain_2.v1.lua")]);
    assert_eq!(manifest.presets[0].id, "night", "the first is the default");

    // Without presets the list is empty: the world runs init.lua.
    let root = temp();
    let installer = offline(root.0.join("worlds"));
    installer.import_zip(&local_zip(&root, &custom_zip("harbor")), |_, _| Ok(())).unwrap();
    assert!(installer.manifest("harbor").unwrap().presets.is_empty());

    // The longest list allowed.
    let root = temp();
    let many: Vec<(String, String)> = (0..32).map(|n| (format!("p{n}"), format!("Preset {n}"))).collect();
    let longest = presets(&many.iter().map(|(id, name)| (id.as_str(), name.as_str(), "init.lua")).collect::<Vec<_>>());
    let installer = offline(root.0.join("worlds"));
    installer.import_zip(&local_zip(&root, &wrapped_zip(&manifest_with(|m| m["presets"] = longest))), |_, _| Ok(())).unwrap();
    assert_eq!(installer.manifest("harbor").unwrap().presets.len(), 32);
}

#[test]
fn unusable_presets_are_refused() {
    let too_many: Vec<(String, String)> = (0..33).map(|n| (format!("p{n}"), format!("Preset {n}"))).collect();
    let too_many = presets(&too_many.iter().map(|(id, name)| (id.as_str(), name.as_str(), "init.lua")).collect::<Vec<_>>());
    let one = |id: &str, name: &str, entry: &str| presets(&[(id, name, entry)]);
    let cases: Vec<(serde_json::Value, &str)> = vec![
        (serde_json::json!("night"), "preset"),
        (serde_json::json!({"id": "night", "name": "Night", "entry": "init.lua"}), "preset"),
        (serde_json::json!(["night"]), "preset"),
        (too_many, "preset"),
        (presets(&[("night", "Night", "init.lua"), ("night", "Night again", "init.lua")]), "preset"),
        (one("Night", "Night", "init.lua"), "preset"),
        (one("-night", "Night", "init.lua"), "preset"),
        (one("night", "", "init.lua"), "preset"),
        (one("night", "Night", "../init.lua"), "preset"),
        (one("night", "Night", "scripts/night.lua"), "preset"),
        (one("night", "Night", "Night.lua"), "preset"),
        (one("night", "Night", "night.txt"), "preset"),
        (one("night", "Night", ".night.lua"), "preset"),
        (one("night", "Night", "C:night.lua"), "preset"),
        (serde_json::json!([{"id": "night", "name": "Night"}]), "preset"),
        // A listed entry must be in the ZIP.
        (one("night", "Night", "night.lua"), "night.lua"),
    ];
    for (listed, expected) in cases {
        let root = temp();
        let custom = root.0.join("worlds/custom");
        let label = listed.to_string();
        let json = manifest_with(|m| m["presets"] = listed);
        let installer = offline(root.0.join("worlds"));
        let error = installer.import_zip(&local_zip(&root, &wrapped_zip(&json)), |_, _| panic!("checked refused presets")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData, "{label}: {error}");
        assert!(error.to_string().to_lowercase().contains(expected), "{label}: {error}");
        assert!(!installer.status("harbor").installed, "{label}");
        assert!(!custom.exists() || names(&custom).is_empty(), "{label}: scratch is removed");
    }

    // Presets never replace the root init.lua.
    let root = temp();
    let json = manifest_with(|m| m["presets"] = presets(&[("day", "Day", "day.lua")]));
    let items = [folder(&format!("{WRAPPER}/")), file(&format!("{WRAPPER}/world.json"), json.as_bytes()), file(&format!("{WRAPPER}/day.lua"), b"return {}")];
    let error = offline(root.0.join("worlds")).import_zip(&local_zip(&root, &zip(&items)), |_, _| panic!("checked a world without init.lua")).unwrap_err();
    assert!(error.to_string().contains("missing init.lua"), "{error}");
}

#[test]
fn a_catalog_worlds_manifest_and_presets_come_from_its_own_world_json() {
    let root = temp();
    let worlds = root.0.join("worlds");
    let mut internal: serde_json::Value = serde_json::from_str(&demo_manifest()).unwrap();
    internal["presets"] = presets(&[("night", "Night", "init.lua"), ("day", "Day", "day.lua")]);
    let internal = internal.to_string();
    let mut items = world(&[file("demo/day.lua", b"return {}")]);
    items[4].data = internal.clone().into_bytes();
    let archive = zip(&items);
    let installer = serve(worlds.clone(), published(&internal, DOWNLOAD, &archive, |_| {}), archive, Gate::None).installer;
    assert!(installer.manifest(ID).is_none(), "not installed yet");
    installer.install(ID);
    assert!(settle(&installer, ID).installed, "{:?}", installer.last_error(ID));
    for installer in [&installer, &offline(worlds.clone())] {
        let manifest = installer.manifest(ID).expect("an official world's manifest");
        assert_eq!((manifest.id.as_str(), manifest.name.as_str(), manifest.version.as_str()), (ID, "Demo", VERSION));
        let ids: Vec<_> = manifest.presets.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["night", "day"]);
    }
}

#[test]
fn installed_thumbnails_are_reused_offline() {
    // A catalog world's thumbnail ships inside its ZIP.
    let root = temp();
    let worlds = root.0.join("worlds");
    let mut internal: serde_json::Value = serde_json::from_str(&demo_manifest()).unwrap();
    internal["thumbnail"] = "cover.png".into();
    let internal = internal.to_string();
    let mut items = world(&[file("demo/cover.png", &[0x89, b'P', b'N', b'G'])]);
    items[4].data = internal.clone().into_bytes();
    let archive = zip(&items);
    let cover = "https://worlds.example.com/demo/cover.png";
    let published = published(&internal, DOWNLOAD, &archive, |r| r["thumbnail"] = cover.into());
    let online = Installer::with_source(worlds.clone(), DEMO, Box::new(move |url: &str| -> io::Result<Box<dyn Read + Send>> {
        let data = match url {
            MANIFEST_URL => published.clone().into_bytes(),
            DOWNLOAD => archive.clone(),
            _ if url == cover => vec![0x89, b'P', b'N', b'G'],
            _ => return Err(not_found()),
        };
        Ok(Box::new(io::Cursor::new(data)))
    }));
    online.install(ID);
    assert!(settle(&online, ID).installed, "{:?}", online.last_error(ID));
    assert_eq!(online.release(ID).unwrap().thumbnail_url, cover);
    let reopened = offline(worlds.clone());
    let manifest = reopened.manifest(ID).unwrap();
    assert_eq!(manifest.thumbnail, "cover.png");
    assert_eq!(fs::read(worlds.join(ID).join(&manifest.thumbnail)).unwrap(), [0x89, b'P', b'N', b'G']);
    assert!(reopened.status(ID).installed, "no network needed to show it");

    // A personal world's thumbnail likewise stays beside its world.json.
    let root = temp();
    let json = manifest_with(|m| m["thumbnail"] = "cover.webp".into());
    let path = local_zip(&root, &zip(&personal_items(WRAPPER, &json, &[file(&format!("{WRAPPER}/cover.webp"), b"RIFF")])));
    offline(root.0.join("worlds")).import_zip(&path, |_, _| Ok(())).unwrap();
    let reopened = offline(root.0.join("worlds"));
    let manifest = reopened.manifest("harbor").unwrap();
    assert_eq!(manifest.thumbnail, "cover.webp");
    assert_eq!(fs::read(reopened.custom_folder("harbor").unwrap().join(&manifest.thumbnail)).unwrap(), b"RIFF");
}

#[test]
fn incompatible_files_survive_reopening_until_removed() {
    let root = temp();
    let dir = root.0.join("worlds");
    let manifest = demo_manifest();
    let archive = zip(&[file("demo/demo.pck", b"GDPC"), file("demo/world.json", manifest.as_bytes())]);
    let first = installer(dir.clone(), archive.clone());
    first.install(ID);
    let failed = settle(&first, ID);
    assert!(failed.error && failed.incompatible && !failed.installed);
    let reopened = installer(dir.clone(), archive);
    assert!(reopened.status(ID).incompatible);
    assert_eq!(reopened.status(ID).bytes, 4 + manifest.len() as u64);
    assert_eq!(fs::read(dir.join("demo/demo.pck")).unwrap(), b"GDPC");
    reopened.remove(ID);
    assert_eq!(settle(&reopened, ID), Status::default());
    assert!(!dir.join(ID).exists());
}

#[test]
fn init_and_world_json_alone_are_a_compatible_world() {
    let root = temp();
    let installer = installer(root.0.join("worlds"), zip(&[file("demo/init.lua", b"return {}"), file("demo/world.json", demo_manifest().as_bytes())]));
    installer.install(ID);
    assert!(settle(&installer, ID).installed);
}

#[test]
fn unsafe_or_corrupt_archives_are_refused() {
    let symlink = Item { mode: 0o120_777, ..file("demo/link", b"/etc/passwd") };
    let corrupt = Item { crc: Some(1), ..file("demo/bad.bin", &[3; 64]) };
    let cases: Vec<(Vec<Item>, &str)> = vec![
        (world(&[file("demo/../../evil", b"x")]), "unsafe path"),
        (world(&[file("/tmp/evil", b"x")]), "outside demo/"),
        (world(&[file("other/evil", b"x")]), "outside demo/"),
        (world(&[file("demo\\..\\evil", b"x")]), "unsafe path"),
        (world(&[file("C:/evil", b"x")]), "unsafe path"),
        (world(&[file("demo//evil", b"x")]), "unsafe path"),
        (world(&[symlink]), "not a plain file"),
        (world(&[file("demo/INIT.lua", b"{}")]), "appears twice"),
        (world(&[corrupt]), "CRC"),
        (vec![file("demo", b"x")], "must hold one folder"),
    ];
    for (items, expected) in cases {
        let root = temp();
        let installer = installer(root.0.join("worlds"), zip(&items));
        installer.install(ID);
        let status = settle(&installer, ID);
        let error = installer.last_error(ID).unwrap_or_default();
        assert!(status.error && !status.installed, "{expected}: {error}");
        assert!(error.contains(expected), "{expected}: {error}");
        assert_eq!(names(&root.0), ["worlds"], "nothing lands beside the worlds folder");
        assert!(names(&root.0.join("worlds")).is_empty(), "{expected}: scratch is removed");
    }
}

#[test]
fn remove_deletes_the_world() {
    let root = temp();
    let worlds = root.0.join("worlds");
    let installer = installer(worlds.clone(), zip(&world(&[])));
    installer.install(ID);
    assert!(settle(&installer, ID).installed);
    installer.remove(ID);
    assert_eq!(settle(&installer, ID), Status::default());
    assert_eq!(stages(&installer).last(), Some(&Stage::Removing));
    assert!(names(&worlds).is_empty());
    installer.remove(ID);
    assert_eq!(settle(&installer, ID), Status::default(), "removing a missing world is not an error");
}

#[test]
fn remove_during_an_install_cancels_it_and_removes_the_world() {
    let root = temp();
    let worlds = root.0.join("worlds");
    plant_previous(&worlds);
    let archive = zip(&world(&[]));
    let half = archive.len() as u64 / 2;
    let server = serve(worlds.clone(), metadata(&archive, |_| {}), archive, Gate::HalfDownload);
    server.installer.install(ID);
    wait_until(&server.installer, |status| status.bytes == half);
    server.installer.remove(ID);
    server.release.send(()).unwrap();
    assert_eq!(settle(&server.installer, ID), Status::default());
    assert_eq!(stages(&server.installer), [Stage::Checking, Stage::Downloading, Stage::Removing]);
    assert!(names(&worlds).is_empty());
}

#[test]
fn an_unknown_world_reports_an_error() {
    let root = temp();
    let installer = Installer::new(root.0.join("worlds"));
    installer.install("snowy-hill");
    let status = installer.status("snowy-hill");
    assert!(status.error && !status.busy && !status.installed && status.stage == Stage::Idle);
    assert!(installer.last_error("snowy-hill").unwrap().contains("not in the world catalog"));
    assert!(installer.entry("snowy-hill").is_none());
}

#[test]
fn scratch_from_an_interrupted_run_is_removed_at_startup() {
    let root = temp();
    let worlds = root.0.join("worlds");
    fs::create_dir_all(worlds.join(".demo-install-1-0/demo")).unwrap();
    fs::write(worlds.join(".demo-download-1-1"), b"partial").unwrap();
    fs::write(worlds.join(".other-download-1-1"), b"kept").unwrap();
    let _installer = installer(worlds.clone(), zip(&world(&[])));
    assert_eq!(names(&worlds), [".other-download-1-1"]);
}

#[test]
fn a_catalog_only_installer_leaves_personal_folders_alone() {
    let root = temp();
    let worlds = root.0.join("worlds");
    let personal = worlds.join("custom/.git");
    fs::create_dir_all(&personal).unwrap();
    let archive = zip(&world(&[]));
    let body = metadata(&archive, |_| {});
    let fetch: Arc<Fetch> = Arc::new(move |url: &str| {
        let data = if url == MANIFEST_URL { body.clone().into_bytes() } else { archive.clone() };
        Ok(Box::new(io::Cursor::new(data)) as Box<dyn Read + Send>)
    });
    let installer = Installer::without_cleanup(worlds, DEMO, fetch.clone(), fetch);
    assert_eq!(installer.latest(ID).unwrap().manifest.version, VERSION);
    assert!(installer.latest("custom").is_err());
    installer.install(ID);
    assert!(settle(&installer, ID).installed);
    assert_eq!(installer.installed_version(ID).as_deref(), Some(VERSION));
    assert!(personal.is_dir());
}

#[test]
fn status_polling_avoids_repeated_filesystem_probes_while_busy_and_idle() {
    let root = temp();
    let worlds = root.0.join("worlds");
    let items = world(&[]);
    let total = unpacked(&items);
    let archive = zip(&items);
    let half = archive.len() as u64 / 2;
    let server = serve(worlds, metadata(&archive, |_| {}), archive, Gate::HalfDownload);

    for _ in 0..20 {
        assert_eq!(server.installer.status(ID), Status::default());
    }
    assert_eq!(server.installer.probe_count(), 1, "idle polls within refresh window reuse one probe");

    server.installer.install(ID);
    let downloading = wait_until(&server.installer, |status| status.bytes == half);
    assert!(!downloading.installed && downloading.busy && downloading.stage == Stage::Downloading);
    assert_eq!(server.installer.probe_count(), 1, "busy progress polling does not re-probe disk");

    // Even if a download runs longer than the idle refresh interval, polling stays probe-free.
    server.installer.advance_clock(DISK_REFRESH_INTERVAL * 3);
    for _ in 0..50 {
        let status = server.installer.status(ID);
        assert!(status.busy && !status.installed && status.bytes == half);
    }
    assert_eq!(server.installer.probe_count(), 1);

    server.release.send(()).unwrap();
    let done = settle(&server.installer, ID);
    assert_eq!(done, Status { installed: true, stage: Stage::Idle, bytes: total, total_bytes: total, busy: false, unpublished: false, incompatible: false, error: false });
    assert_eq!(server.installer.probe_count(), 2, "completion records post-job disk state once");

    for _ in 0..20 {
        assert_eq!(server.installer.status(ID), done);
    }
    assert_eq!(server.installer.probe_count(), 2);
}

#[test]
fn status_updates_accurately_on_cancellation_and_removal_without_poll_probes() {
    // Cancelling a reinstall over an existing copy must keep `installed` true
    // while busy without re-probing, then report uninstalled once removal ends.
    let root = temp();
    let worlds = root.0.join("worlds");
    plant_previous(&worlds);
    let archive = zip(&world(&[]));
    let half = archive.len() as u64 / 2;
    let server = serve(worlds.clone(), metadata(&archive, |_| {}), archive, Gate::HalfDownload);

    let initial = server.installer.status(ID);
    assert!(initial.installed && initial.bytes > 0);
    assert_eq!(server.installer.probe_count(), 1);

    server.installer.install(ID);
    let downloading = wait_until(&server.installer, |status| status.bytes == half);
    assert!(downloading.installed && downloading.busy);
    assert_eq!(server.installer.probe_count(), 1);

    server.installer.remove(ID);
    for _ in 0..10 {
        assert!(server.installer.status(ID).busy);
    }
    assert_eq!(server.installer.probe_count(), 1);

    server.release.send(()).unwrap();
    assert_eq!(settle(&server.installer, ID), Status::default());
    assert_eq!(server.installer.probe_count(), 2);
    assert!(names(&worlds).is_empty());

    // Starting an install without a prior idle status call probes at most once while busy.
    let root = temp();
    let worlds = root.0.join("worlds");
    let archive = zip(&world(&[]));
    let server = serve(worlds, metadata(&archive, |_| {}), archive, Gate::Metadata);
    server.installer.install(ID);
    for _ in 0..20 {
        let status = server.installer.status(ID);
        assert!(status.busy && !status.installed && status.stage == Stage::Checking);
    }
    assert_eq!(server.installer.probe_count(), 1);
    server.installer.remove(ID);
    server.release.send(()).unwrap();
    assert_eq!(settle(&server.installer, ID), Status::default());
    assert_eq!(server.installer.probe_count(), 2);

    // Standalone removal of an installed world updates status via finish() without poll probes.
    let root = temp();
    let worlds = root.0.join("worlds");
    let installer = installer(worlds.clone(), zip(&world(&[])));
    installer.install(ID);
    assert!(settle(&installer, ID).installed);
    let before_remove = installer.probe_count();
    installer.remove(ID);
    assert_eq!(settle(&installer, ID), Status::default());
    assert_eq!(installer.probe_count(), before_remove + 1);
    assert!(names(&worlds).is_empty());
}

#[test]
fn idle_status_refreshes_external_filesystem_changes_after_bounded_interval() {
    let root = temp();
    let worlds = root.0.join("worlds");
    let installer = installer(worlds.clone(), zip(&world(&[])));

    assert!(!installer.status(ID).installed);
    assert_eq!(installer.probe_count(), 1);

    // External install is not re-probed until DISK_REFRESH_INTERVAL elapses.
    plant_previous(&worlds);
    assert!(!installer.status(ID).installed);
    assert_eq!(installer.probe_count(), 1);

    installer.advance_clock(DISK_REFRESH_INTERVAL);
    let planted = installer.status(ID);
    assert!(planted.installed && planted.bytes == 24 && planted.total_bytes == 24);
    assert_eq!(installer.probe_count(), 2);

    // Immediate follow-up poll stays cached, even if folder size changes externally.
    fs::write(worlds.join("demo/extra.bin"), [9u8; 100]).unwrap();
    assert_eq!(installer.status(ID), planted);
    assert_eq!(installer.probe_count(), 2);

    installer.advance_clock(DISK_REFRESH_INTERVAL);
    let grown = installer.status(ID);
    assert!(grown.installed && grown.bytes == 124 && grown.total_bytes == 124);
    assert_eq!(installer.probe_count(), 3);

    // External removal of a required file is observed on the next bounded refresh.
    fs::remove_file(worlds.join("demo/init.lua")).unwrap();
    assert_eq!(installer.status(ID), grown);
    assert_eq!(installer.probe_count(), 3);

    installer.advance_clock(DISK_REFRESH_INTERVAL);
    assert_eq!(installer.status(ID), Status { incompatible: true, bytes: 116, total_bytes: 116, ..Status::default() });
    assert_eq!(installer.probe_count(), 4);
}

/// Set GRAFFITTY_BISTRO_FIXTURE to a `tools/pack_world.py` output folder:
/// the public world.json beside the ZIP it names, plus the `bistro/` source
/// folder. Stream that release through the mobile install path and compare
/// the extracted files with the source without running Lua.
#[test]
#[ignore = "requires a locally packed Bistro release"]
fn local_bistro_release_round_trip() {
    fn digest(path: &Path) -> String {
        let mut hash = Sha256::new();
        io::copy(&mut fs::File::open(path).unwrap(), &mut hash).unwrap();
        format!("{:x}", hash.finalize())
    }

    let fixture = PathBuf::from(std::env::var_os("GRAFFITTY_BISTRO_FIXTURE").unwrap());
    let bistro = CATALOG.iter().find(|entry| entry.id == "bistro").unwrap();
    let published = fs::read_to_string(fixture.join("world.json")).unwrap();
    let release = Release::parse(&published, bistro.manifest_url, Some(bistro.id)).unwrap();
    // The ZIP sits beside the public world.json, under its `dist.url` name.
    let name = release.url.rsplit('/').next().unwrap().to_owned();
    let archive = fixture.join(&name);
    let size = fs::metadata(&archive).unwrap().len();
    assert_eq!((release.size, release.sha256.as_str()), (size, digest(&archive).as_str()), "{name} matches world.json");
    let root = temp();
    let worlds = root.0.join("worlds/bevy");
    let (download, thumbnail) = (release.url.clone(), release.thumbnail_url.clone());
    let installer = Installer::with_source(worlds.clone(), CATALOG, Box::new(move |url| {
        if url == bistro.manifest_url {
            return Ok(Box::new(io::Cursor::new(published.clone())));
        }
        if url == thumbnail {
            return Err(not_found());
        }
        assert_eq!(url, download);
        Ok(Box::new(fs::File::open(&archive)?))
    }));
    installer.install(bistro.id);
    let status = settle_with_timeout(&installer, bistro.id, Duration::from_secs(300));
    assert_eq!(installer.last_error(bistro.id), None);
    let installed = worlds.join(bistro.id);
    assert!(status.installed && status.bytes > 0);
    assert_eq!(status.bytes, folder_size(&installed));
    assert_eq!(last_in(&installer, Stage::Downloading), (size, size));
    assert_eq!(last_in(&installer, Stage::Verifying), (size, size));
    assert_eq!(last_in(&installer, Stage::Extracting), (status.bytes, status.bytes));
    assert_eq!(names(&worlds), [bistro.id], "the ZIP's wrapper folder never shows");
    // pack_world rewrites world.json; every other file is the source's.
    for name in ["init.lua", "camera.json", "bistro.mesh"] {
        assert_eq!(digest(&installed.join(name)), digest(&fixture.join("bistro").join(name)), "{name}");
    }
    let manifest = installer.manifest(bistro.id).expect("the installed world.json");
    assert_eq!((manifest.id.as_str(), manifest.name.as_str(), manifest.version.as_str()), (bistro.id, release.manifest.name.as_str(), release.manifest.version.as_str()));
    assert_eq!(manifest.presets, release.manifest.presets);
    assert_eq!(installer.installed_version(bistro.id), Some(release.manifest.version.clone()));
    installer.remove(bistro.id);
    assert_eq!(settle(&installer, bistro.id), Status::default());
    assert!(names(&worlds).is_empty());
}

/// Check the published Bistro world.json over the network with
/// `cargo test -p graffitty-world-installer bistros_published_world_json -- --ignored`.
#[test]
#[ignore]
fn bistros_published_world_json_has_a_download() {
    let bistro = CATALOG.iter().find(|entry| entry.id == "bistro").unwrap();
    let mut body = String::new();
    public::get(bistro.manifest_url).unwrap().read_to_string(&mut body).unwrap();
    let release = Release::parse(&body, bistro.manifest_url, Some(bistro.id)).unwrap();
    assert_eq!(release.manifest.id, "bistro");
    assert!(release.url.starts_with("https://") && release.size > 0, "{release:?}");
    assert!(release.thumbnail_url.starts_with("https://"), "{release:?}");
}

/// An installer that fails the test if it touches the network.
fn offline(worlds: PathBuf) -> Installer {
    Installer::with_source(worlds, DEMO, Box::new(|url: &str| -> io::Result<Box<dyn Read + Send>> { panic!("used the network: {url}") }))
}

/// `archive` saved as `<root>/import.zip`.
fn local_zip(root: &Dir, archive: &[u8]) -> PathBuf {
    let path = root.0.join("import.zip");
    fs::write(&path, archive).unwrap();
    path
}

/// A personal world's world.json for `id`, for every Graffitty version.
fn manifest(id: &str) -> String {
    manifest_with(|manifest| manifest["id"] = id.into())
}

/// The required world.json for `harbor`, edited by `edit`.
fn manifest_with(edit: impl FnOnce(&mut serde_json::Value)) -> String {
    let mut manifest = serde_json::json!({"id": "harbor", "name": "Harbor", "version": "1.0.0", "engines": {"graffitty": "*"}});
    edit(&mut manifest);
    manifest.to_string()
}

/// A personal world zip: one `wrapper/` folder holding init.lua and
/// `manifest` as world.json, plus `extra`.
fn personal_items(wrapper: &str, manifest: &str, extra: &[Item]) -> Vec<Item> {
    let mut items = vec![
        folder(&format!("{wrapper}/")),
        file(&format!("{wrapper}/world.json"), manifest.as_bytes()),
        file(&format!("{wrapper}/init.lua"), b"return {}"),
        file(&format!("{wrapper}/camera.json"), b"{}"),
    ];
    items.extend(extra.iter().map(|item| Item { name: item.name.clone(), data: item.data.clone(), ..*item }));
    items
}

/// A minimal personal world `id` in a wrapper folder of the same name, plus `extra`.
fn custom_items(id: &str, extra: &[Item]) -> Vec<Item> {
    personal_items(id, &manifest(id), extra)
}

fn custom_zip(id: &str) -> Vec<u8> {
    zip(&custom_items(id, &[]))
}

/// The personal world `harbor` in a wrapper folder named otherwise, as
/// GitHub's source zips are.
const WRAPPER: &str = "harbor-world-main";

fn wrapped_zip(manifest: &str) -> Vec<u8> {
    zip(&personal_items(WRAPPER, manifest, &[]))
}

#[cfg(unix)]
fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn custom_ids_are_short_lowercase_names_outside_the_catalog() {
    let longest = "a".repeat(MAX_CUSTOM_ID);
    for id in ["harbor", "a", "moon-2", "a--b", "7", "snowy-hill", longest.as_str()] {
        assert!(custom_id(id), "{id}");
    }
    let too_long = "a".repeat(MAX_CUSTOM_ID + 1);
    let refused = ["", "-a", "a-", "-", "Harbor", "a_b", "a.b", "a b", "../x", "a/b", "é", "flat-2d", "flat-3d", "bistro"];
    for id in refused.iter().copied().chain([too_long.as_str()]) {
        assert!(!custom_id(id), "{id}");
    }
}

#[test]
fn import_zip_names_the_world_by_its_manifest_and_checks_it_in_private_staging() {
    let root = temp();
    let worlds = root.0.join("worlds");
    let custom = worlds.join("custom");
    let textures = [folder(&format!("{WRAPPER}/textures/")), file(&format!("{WRAPPER}/textures/a.png"), &[1; 300])];
    let items = personal_items(WRAPPER, &manifest("harbor"), &textures);
    let archive = zip(&items);
    let path = local_zip(&root, &archive);
    let installer = offline(worlds.clone());
    let mut checked = None;
    let id = installer
        .import_zip(&path, |id, staged| {
            assert_eq!(id, "harbor");
            assert!(staged.join("init.lua").is_file() && staged.join("world.json").is_file(), "{staged:?}");
            // The staging scratch belongs to the manifest's id, so startup
            // clears it; the wrapper never names anything outside it.
            let scratch = staged.ancestors().find(|dir| dir.parent() == Some(custom.as_path())).expect("staged under custom/");
            assert!(scratch.file_name().unwrap().to_str().unwrap().starts_with(".harbor-import-"), "{scratch:?}");
            #[cfg(unix)]
            assert_eq!(mode(scratch), 0o700, "staging is private");
            assert!(!custom.join("harbor").exists(), "checked before the move");
            assert!(!custom.join(WRAPPER).exists());
            checked = Some(fs::read(staged.join("textures/a.png"))?);
            Ok(())
        })
        .unwrap();
    assert_eq!(id, "harbor");
    assert_eq!(checked.unwrap(), [1; 300]);
    let total = unpacked(&items);
    let size = archive.len() as u64;
    assert_eq!(installer.status("harbor"), Status { installed: true, bytes: total, total_bytes: total, ..Status::default() });
    assert_eq!(stages(&installer), [Stage::Verifying, Stage::Extracting, Stage::Installing]);
    assert_eq!(last_in(&installer, Stage::Verifying), (size, size));
    assert_eq!(last_in(&installer, Stage::Extracting), (total, total));
    assert_eq!(installer.custom_ids(), ["harbor"]);
    assert_eq!(installer.manifest("harbor").unwrap().id, "harbor");
    assert_eq!(names(&worlds), ["custom"]);
    assert_eq!(names(&custom), ["harbor"]);
    assert_eq!(names(&custom.join("harbor")), ["camera.json", "init.lua", "textures", "world.json"], "the wrapper's contents");
    assert!(path.is_file(), "the chosen zip stays where it was");
}

#[test]
fn the_manifest_names_the_world_never_its_wrapper() {
    // Any safe wrapper, even one named like a built-in or another world.
    for wrapper in ["harbor", WRAPPER, "moon", "bistro", "flat-2d", "download-2"] {
        let root = temp();
        let custom = root.0.join("worlds/custom");
        let installer = offline(root.0.join("worlds"));
        let path = local_zip(&root, &zip(&personal_items(wrapper, &manifest("harbor"), &[])));
        let id = installer
            .import_zip(&path, |id, staged| {
                assert_eq!(id, "harbor", "{wrapper}");
                assert!(staged.join("world.json").is_file(), "{wrapper}: {staged:?}");
                Ok(())
            })
            .unwrap();
        assert_eq!(id, "harbor", "{wrapper}");
        assert_eq!(installer.custom_ids(), ["harbor"], "{wrapper}");
        assert_eq!(names(&custom), ["harbor"], "{wrapper}");
        assert!(installer.status("harbor").installed, "{wrapper}");
        if wrapper != "harbor" {
            assert!(!installer.status(wrapper).installed, "{wrapper}");
        }
        assert!(!installer.status(ID).installed && !installer.status(ID).error, "{wrapper}: touched the catalog world");
    }
}

#[test]
fn the_manifest_name_is_display_text_only() {
    for name in ["Harbor", "Harbor Bay", "Le Havre (été)", "港 ☀", "bistro", "../flat-2d"] {
        let root = temp();
        let custom = root.0.join("worlds/custom");
        let installer = offline(root.0.join("worlds"));
        let path = local_zip(&root, &wrapped_zip(&manifest_with(|manifest| manifest["name"] = name.into())));
        assert_eq!(installer.import_zip(&path, |_, _| Ok(())).unwrap(), "harbor", "{name}");
        assert_eq!(names(&custom), ["harbor"], "{name}");
    }
}

#[test]
fn a_personal_zip_needs_a_compatible_manifest_beside_init_lua() {
    let without = |key: &'static str| manifest_with(move |manifest| drop(manifest.as_object_mut().unwrap().remove(key)));
    let with = |key: &'static str, value: serde_json::Value| manifest_with(move |manifest| manifest[key] = value);
    let mut cases: Vec<(Vec<u8>, &str)> = vec![
        // No manifest at all, or none beside init.lua.
        (zip(&[folder(&format!("{WRAPPER}/")), file(&format!("{WRAPPER}/init.lua"), b"return {}")]), "world.json"),
        (
            zip(&[
                folder(&format!("{WRAPPER}/")),
                file(&format!("{WRAPPER}/init.lua"), b"return {}"),
                folder(&format!("{WRAPPER}/meta/")),
                file(&format!("{WRAPPER}/meta/world.json"), manifest("harbor").as_bytes()),
            ]),
            "world.json",
        ),
        (wrapped_zip(""), "world.json"),
        (wrapped_zip("{\"id\":"), "world.json"),
        (wrapped_zip("[]"), "world.json"),
        (wrapped_zip("\"harbor\""), "world.json"),
        (wrapped_zip(&without("id")), "world.json"),
        (wrapped_zip(&without("name")), "world.json"),
        (wrapped_zip(&without("version")), "world.json"),
        (wrapped_zip(&without("engines")), "world.json"),
        (wrapped_zip(&with("id", serde_json::json!(7))), "world.json"),
        (wrapped_zip(&with("name", "".into())), "world.json"),
        (wrapped_zip(&with("name", serde_json::json!(7))), "world.json"),
        (wrapped_zip(&with("version", "1.0".into())), "world.json"),
        (wrapped_zip(&with("version", "one".into())), "world.json"),
        (wrapped_zip(&with("engines", serde_json::json!({}))), "world.json"),
        (wrapped_zip(&with("engines", serde_json::json!({"graffitty": 1}))), "world.json"),
        (wrapped_zip(&with("engines", serde_json::json!("*"))), "world.json"),
        // A manifest for a newer Graffitty.
        (wrapped_zip(&with("engines", serde_json::json!({"graffitty": ">999.0.0"}))), "incompatible"),
    ];
    // A manifest without init.lua is still no world.
    cases.push((
        zip(&[folder(&format!("{WRAPPER}/")), file(&format!("{WRAPPER}/world.json"), manifest("harbor").as_bytes())]),
        "missing init.lua",
    ));
    for (archive, expected) in cases {
        let root = temp();
        let custom = root.0.join("worlds/custom");
        let installer = offline(root.0.join("worlds"));
        let error = installer.import_zip(&local_zip(&root, &archive), |_, _| panic!("checked a refused zip")).unwrap_err();
        assert_eq!(error.kind(), if expected == "incompatible" { io::ErrorKind::Unsupported } else { io::ErrorKind::InvalidData }, "{expected}: {error}");
        assert!(error.to_string().contains(expected), "{expected}: {error}");
        assert!(!installer.status("harbor").installed && !installer.status("harbor").busy, "{expected}");
        assert!(!installer.status(WRAPPER).installed, "{expected}");
        assert!(!custom.exists() || names(&custom).is_empty(), "{expected}: scratch is removed");
    }
}

#[test]
fn a_second_zip_for_the_same_id_never_replaces_the_first() {
    let root = temp();
    let custom = root.0.join("worlds/custom");
    let installer = offline(root.0.join("worlds"));
    installer.import_zip(&local_zip(&root, &custom_zip("harbor")), |_, _| Ok(())).unwrap();
    let mut newer = personal_items("harbor-v2", &manifest_with(|manifest| manifest["version"] = "2.0.0".into()), &[]);
    newer[2].data = b"return { newer = true }".to_vec();
    let error = installer.import_zip(&local_zip(&root, &zip(&newer)), |_, _| panic!("checked a duplicate")).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");
    assert_eq!(fs::read(custom.join("harbor/init.lua")).unwrap(), b"return {}");
    assert_eq!(names(&custom), ["harbor"], "nothing else is installed or left behind");

    let initial = installer.manifest("harbor").unwrap();
    assert_eq!(initial.version, "1.0.0");
    assert!(Arc::ptr_eq(&initial, &installer.manifest("harbor").unwrap()));
    installer.remove_custom("harbor").unwrap();
    assert!(installer.manifest("harbor").is_none());
    installer.import_zip(&local_zip(&root, &zip(&newer)), |_, _| Ok(())).unwrap();
    assert_eq!(installer.manifest("harbor").unwrap().version, "2.0.0");

    // One zip holding the manifest twice is refused as any duplicate entry.
    let mut twice = personal_items(WRAPPER, &manifest("moon"), &[]);
    twice.push(file(&format!("{WRAPPER}/World.json"), manifest("moon").as_bytes()));
    let error = installer.import_zip(&local_zip(&root, &zip(&twice)), |_, _| panic!("checked a duplicate entry")).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData, "{error}");
    assert!(error.to_string().contains("appears twice"), "{error}");
    assert_eq!(names(&custom), ["harbor"]);
}

#[test]
fn an_id_outside_the_catalog_is_an_ordinary_personal_world() {
    let root = temp();
    let worlds = root.0.join("worlds");
    let installer = Installer::with_source(worlds.clone(), CATALOG, Box::new(|url: &str| -> io::Result<Box<dyn Read + Send>> { panic!("used the network: {url}") }));
    assert!(installer.entry("snowy-hill").is_none());
    let path = local_zip(&root, &custom_zip("snowy-hill"));
    assert_eq!(installer.import_zip(&path, |_, _| Ok(())).unwrap(), "snowy-hill");
    assert!(installer.status("snowy-hill").installed);
    assert_eq!(installer.custom_folder("snowy-hill"), Some(worlds.join("custom/snowy-hill")));
    installer.install("snowy-hill");
    assert!(installer.last_error("snowy-hill").unwrap().contains("not in the world catalog"));
    installer.remove_custom("snowy-hill").unwrap();
    assert!(installer.custom_ids().is_empty());
}

#[test]
fn imports_never_take_a_catalog_reserved_or_unsafe_id_or_folder() {
    let long = "a".repeat(MAX_CUSTOM_ID + 1);
    let mut empty_archive = 0x0605_4b50u32.to_le_bytes().to_vec();
    empty_archive.resize(22, 0);
    let id = |id: &str| wrapped_zip(&manifest(id));
    let cases: Vec<(Vec<u8>, &str)> = vec![
        // The manifest's id: built-in, catalog or not a custom id. A
        // wrapper named for the world never rescues it.
        (id(ID), "demo is reserved"),
        (id("bistro"), "bistro is reserved"),
        (id("flat-2d"), "flat-2d is reserved"),
        (id("flat-3d"), "flat-3d is reserved"),
        (zip(&personal_items("harbor", &manifest("bistro"), &[])), "bistro is reserved"),
        (id("-harbor"), "1 to 48 lowercase letters"),
        (id("harbor-"), "1 to 48 lowercase letters"),
        (id(&long), "1 to 48 lowercase letters"),
        (id(""), "1 to 48 lowercase letters"),
        (id("Harbor"), "1 to 48 lowercase letters"),
        (id("har_bor"), "1 to 48 lowercase letters"),
        (id("../harbor"), "1 to 48 lowercase letters"),
        (id("harbor/moon"), "1 to 48 lowercase letters"),
        // A catalog release zip, world.json and all, is never a personal world.
        (zip(&world(&[])), "demo is reserved"),
        // The one wrapper folder must be safe.
        (zip(&[folder("../"), file("../init.lua", b"x")]), "must hold one folder"),
        (zip(&[folder(".hidden/"), file(".hidden/init.lua", b"x")]), "must hold one folder"),
        (zip(&[file("init.lua", b"return {}")]), "must hold one folder"),
        (zip(&[folder("harbor/"), file("harbor/init.lua", b"x"), file("moon/init.lua", b"x")]), "outside harbor/"),
        (empty_archive, "holds no world folder"),
    ];
    for (archive, expected) in cases {
        let root = temp();
        let worlds = root.0.join("worlds");
        let installer = offline(worlds.clone());
        let error = installer.import_zip(&local_zip(&root, &archive), |_, _| panic!("checked a refused zip")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData, "{expected}: {error}");
        assert!(error.to_string().contains(expected), "{expected}: {error}");
        assert!(!worlds.exists(), "{expected}: wrote files");
        assert!(!installer.status(ID).installed && !installer.status(ID).error, "{expected}: touched the catalog world");
    }
}

#[test]
fn import_zip_never_replaces_a_world() {
    let root = temp();
    let custom = root.0.join("worlds/custom");
    let path = local_zip(&root, &custom_zip("harbor"));
    let plant = || {
        fs::create_dir_all(custom.join("harbor")).unwrap();
        fs::write(custom.join("harbor/init.lua"), b"previous").unwrap();
    };
    plant();
    let installer = offline(root.0.join("worlds"));
    let error = installer.import_zip(&path, |_, _| panic!("checked an import that cannot install")).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");
    assert!(installer.status("harbor").error);
    assert_eq!(fs::read(custom.join("harbor/init.lua")).unwrap(), b"previous");

    // A world written while the import runs is kept as well.
    fs::remove_dir_all(custom.join("harbor")).unwrap();
    let error = installer
        .import_zip(&path, |_, _| {
            plant();
            Ok(())
        })
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");
    assert_eq!(fs::read(custom.join("harbor/init.lua")).unwrap(), b"previous");
    assert_eq!(names(&custom), ["harbor"], "scratch is removed");
}

#[test]
fn a_failed_check_installs_nothing() {
    let root = temp();
    let custom = root.0.join("worlds/custom");
    let path = local_zip(&root, &custom_zip("harbor"));
    let installer = offline(root.0.join("worlds"));
    let error = installer.import_zip(&path, |_, _| Err(invalid("not a Graffitty world"))).unwrap_err();
    assert_eq!(error.to_string(), "not a Graffitty world");
    let status = installer.status("harbor");
    assert!(status.error && !status.installed && !status.busy, "{status:?}");
    assert_eq!(installer.last_error("harbor").unwrap(), "not a Graffitty world");
    assert!(names(&custom).is_empty());
}

#[test]
fn tiny_truncated_unbounded_or_incomplete_zips_are_refused() {
    let valid = custom_zip("harbor");
    let mut empty_archive = 0x0605_4b50u32.to_le_bytes().to_vec();
    empty_archive.resize(22, 0);
    let cases: Vec<(Vec<u8>, &str)> = vec![
        (Vec::new(), "not a zip archive"),
        (b"PK\x05".to_vec(), "not a zip archive"),
        (b"PK\x05\x06".to_vec(), "not a zip archive"),
        (empty_archive[..21].to_vec(), "not a zip archive"),
        (valid[..valid.len() / 2].to_vec(), "not a zip archive"),
        (valid[..valid.len() - 1].to_vec(), "not a zip archive"),
        (zip(&[folder("harbor/"), file("harbor/world.json", manifest("harbor").as_bytes()), file("harbor/camera.json", b"{}")]), "missing init.lua"),
        (zip(&custom_items("harbor", &[file("harbor/../../evil", b"x")])), "unsafe path"),
    ];
    let check = |root: &Dir, path: &Path, expected: &str| {
        let custom = root.0.join("worlds/custom");
        let installer = offline(root.0.join("worlds"));
        let error = installer.import_zip(path, |_, _| panic!("checked a refused archive")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData, "{expected}: {error}");
        assert!(error.to_string().contains(expected), "{expected}: {error}");
        assert!(!installer.status("harbor").installed);
        assert!(!custom.exists() || names(&custom).is_empty(), "{expected}: scratch is removed");
    };
    for (archive, expected) in cases {
        let root = temp();
        check(&root, &local_zip(&root, &archive), expected);
    }
    // A directory claimed larger than the bound is refused before it is
    // read. The padding is sparse.
    let root = temp();
    let path = root.0.join("import.zip");
    let mut padded = fs::File::create(&path).unwrap();
    padded.set_len(archive::MAX_DIRECTORY + 1).unwrap();
    io::Seek::seek(&mut padded, io::SeekFrom::End(0)).unwrap();
    let mut end = 0x0605_4b50u32.to_le_bytes().to_vec();
    for value in [0u16, 0, 1, 1] {
        end.extend_from_slice(&value.to_le_bytes());
    }
    end.extend_from_slice(&(archive::MAX_DIRECTORY as u32 + 1).to_le_bytes());
    end.extend_from_slice(&[0; 6]);
    padded.write_all(&end).unwrap();
    drop(padded);
    check(&root, &path, "too large");
    // Not a regular file: a folder.
    let root = temp();
    check(&root, &root.0, "is not a file");
}

#[test]
fn an_import_reserves_its_world_until_it_finishes() {
    let root = temp();
    let custom = root.0.join("worlds/custom");
    let path = local_zip(&root, &custom_zip("harbor"));
    let installer = Arc::new(offline(root.0.join("worlds")));
    let (entered, checking) = mpsc::channel();
    let (proceed, waiting) = mpsc::channel::<()>();
    let worker = {
        let (installer, path) = (installer.clone(), path.clone());
        std::thread::spawn(move || {
            installer.import_zip(&path, move |_, _| {
                entered.send(()).unwrap();
                waiting.recv().unwrap();
                Ok(())
            })
        })
    };
    checking.recv().unwrap();
    let status = installer.status("harbor");
    assert!(status.busy && status.stage == Stage::Installing, "{status:?}");
    let error = installer.import_zip(&path, |_, _| panic!("a second import ran")).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::ResourceBusy, "{error}");
    assert_eq!(installer.remove_custom("Bad").unwrap_err().kind(), io::ErrorKind::InvalidInput);
    proceed.send(()).unwrap();
    assert_eq!(worker.join().unwrap().unwrap(), "harbor");
    let status = settle(&installer, "harbor");
    assert!(status.installed && !status.error, "{status:?}");
    assert_eq!(names(&custom), ["harbor"]);
}

#[test]
fn removing_during_an_import_cancels_it() {
    for synchronous in [false, true] {
        let root = temp();
        let custom = root.0.join("worlds/custom");
        let path = local_zip(&root, &custom_zip("harbor"));
        let installer = offline(root.0.join("worlds"));
        let error = installer
            .import_zip(&path, |id, _| {
                if synchronous {
                    installer.remove_custom(id).unwrap();
                } else {
                    installer.remove(id);
                }
                Ok(())
            })
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted, "{error}");
        assert_eq!(installer.status("harbor"), Status::default());
        assert!(names(&custom).is_empty());
    }
}

#[test]
fn a_personal_world_removes_now_or_in_the_background() {
    let root = temp();
    let custom = root.0.join("worlds/custom");
    let path = local_zip(&root, &custom_zip("harbor"));
    let installer = offline(root.0.join("worlds"));
    assert_eq!(installer.custom_folder("harbor"), Some(custom.join("harbor")));
    assert_eq!(installer.custom_folder(ID), None, "a catalog world");
    assert_eq!(installer.custom_folder("Bad"), None);
    installer.import_zip(&path, |_, _| Ok(())).unwrap();
    installer.remove_custom("harbor").unwrap();
    let status = installer.status("harbor");
    assert!(!status.installed && !status.busy && !status.error, "{status:?}");
    assert!(installer.custom_ids().is_empty() && names(&custom).is_empty());
    installer.remove_custom("harbor").unwrap();
    for id in [ID, "Bad", "flat-2d"] {
        assert_eq!(installer.remove_custom(id).unwrap_err().kind(), io::ErrorKind::InvalidInput, "{id}");
    }

    installer.import_zip(&path, |_, _| Ok(())).unwrap();
    installer.install("harbor");
    assert!(installer.last_error("harbor").unwrap().contains("not in the world catalog"));
    installer.remove("harbor");
    assert!(!settle(&installer, "harbor").installed);
    assert!(names(&custom).is_empty());
}

#[test]
fn custom_ids_list_only_custom_folders_and_startup_clears_their_scratch() {
    let root = temp();
    let worlds = root.0.join("worlds");
    let custom = worlds.join("custom");
    for name in ["moon", "harbor", "Bad", "bistro", ID, ".harbor-import-1-0"] {
        fs::create_dir_all(custom.join(name)).unwrap();
    }
    fs::write(custom.join("notes"), b"a file").unwrap();
    fs::write(custom.join(".-download-1-1"), b"partial").unwrap();
    let installer = offline(worlds);
    assert_eq!(installer.custom_ids(), ["harbor", "moon"]);
    assert_eq!(names(&custom), ["Bad", "bistro", "demo", "harbor", "moon", "notes"]);
}

#[test]
fn scratch_names_belong_to_exactly_one_world() {
    for (name, owner) in [
        (".a-import-1-0", Some("a")),
        (".a-b-import-1-0", Some("a-b")),
        (".a-import-import-12-3", Some("a-import")),
        (".snowy-hill-download-9-9", Some("snowy-hill")),
        (".-download-1-0", Some("")),
        (".a-import-1", None),
        (".a-unknown-1-0", None),
        (".a-import-x-0", None),
        ("a-import-1-0", None),
        (".DS_Store", None),
    ] {
        assert_eq!(scratch_owner(name), owner, "{name}");
    }
    let root = temp();
    for name in [".a-import-1-0", ".a-b-import-1-0", ".-download-1-0"] {
        fs::create_dir(root.0.join(name)).unwrap();
    }
    remove_scratch(&root.0, "a");
    assert_eq!(names(&root.0), [".-download-1-0", ".a-b-import-1-0"]);
}

const ZIP_URL: &str = "https://downloads.example.com/worlds/harbor.zip?token=secret";

/// An installer serving `body` for [`ZIP_URL`], counting requests.
fn online(worlds: PathBuf, body: io::Result<Vec<u8>>) -> (Installer, Arc<AtomicUsize>) {
    let requests = Arc::new(AtomicUsize::new(0));
    let counted = requests.clone();
    let body = Mutex::new(Some(body));
    let installer = Installer::with_source(worlds, DEMO, Box::new(move |url: &str| -> io::Result<Box<dyn Read + Send>> {
        assert_eq!(url, ZIP_URL);
        counted.fetch_add(1, Ordering::Relaxed);
        let data = body.lock().unwrap().take().expect("one request")?;
        Ok(Box::new(io::Cursor::new(data)))
    }));
    (installer, requests)
}

#[test]
fn import_url_downloads_to_private_scratch_then_imports() {
    let root = temp();
    let custom = root.0.join("worlds/custom");
    let (installer, requests) = online(root.0.join("worlds"), Ok(wrapped_zip(&manifest("harbor"))));
    let id = installer
        .import_url(ZIP_URL, |id, staged| {
            assert_eq!(id, "harbor", "the manifest names it, not the wrapper or the URL");
            let hidden: Vec<_> = names(&custom).into_iter().filter(|name| name.starts_with('.')).collect();
            assert_eq!(hidden.len(), 2, "the download and staging: {hidden:?}");
            let download = hidden.iter().find(|name| name.starts_with(".-download-")).expect("an unowned download");
            #[cfg(unix)]
            assert_eq!(mode(&custom.join(download)), 0o600, "the download is private");
            let _ = download;
            assert!(hidden.iter().any(|name| name.starts_with(".harbor-import-")), "staging belongs to the manifest's id: {hidden:?}");
            assert!(staged.join("init.lua").is_file() && staged.join("world.json").is_file());
            Ok(())
        })
        .unwrap();
    assert_eq!(id, "harbor");
    assert_eq!(requests.load(Ordering::Relaxed), 1);
    assert_eq!(stages(&installer), [Stage::Downloading, Stage::Verifying, Stage::Extracting, Stage::Installing]);
    assert_eq!(names(&custom), ["harbor"], "no scratch remains");
    assert!(installer.status("harbor").installed);
}

#[test]
fn import_url_refuses_unsafe_urls_before_any_request() {
    let long = format!("https://downloads.example.com/{}", "a".repeat(5000));
    let urls = [
        "http://downloads.example.com/a.zip",
        "ftp://downloads.example.com/a.zip",
        "https://user:secret@downloads.example.com/a.zip",
        "https://secret@downloads.example.com/a.zip",
        "https://localhost/a.zip",
        "https://LOCALHOST./a.zip",
        "https://app.localhost/a.zip",
        "https://nas.local/a.zip",
        "https://router/a.zip",
        "https://printer.home.arpa/a.zip",
        "https://127.0.0.1/a.zip",
        "https://127.1/a.zip",
        "https://2130706433/a.zip",
        "https://10.0.0.1/a.zip",
        "https://172.16.5.4:8443/a.zip",
        "https://192.168.1.2/a.zip",
        "https://169.254.169.254/latest/meta-data",
        "https://100.64.0.1/a.zip",
        "https://0.0.0.0/a.zip",
        "https://[::1]/a.zip",
        "https://[::]/a.zip",
        "https://[fd00::1]/a.zip",
        "https://[fe80::1]/a.zip",
        "https://[::ffff:127.0.0.1]/a.zip",
        "not a url",
        "/sdcard/a.zip",
        long.as_str(),
    ];
    for url in urls {
        let root = temp();
        let worlds = root.0.join("worlds");
        let installer = offline(worlds.clone());
        let error = installer.import_url(url, |_, _| panic!("checked a refused URL")).unwrap_err();
        assert!(matches!(error.kind(), io::ErrorKind::PermissionDenied | io::ErrorKind::InvalidInput), "{url}: {error}");
        let message = error.to_string();
        assert!(!message.contains("example") && !message.contains("secret") && !message.contains("a.zip"), "{url}: {message}");
        assert!(!worlds.exists(), "{url}: wrote files");
    }
}

#[test]
fn a_failed_or_refused_download_installs_nothing() {
    let cases: Vec<(io::Result<Vec<u8>>, &str)> = vec![
        (Err(io::Error::other("the server answered HTTP 404")), "HTTP 404"),
        (Ok(b"<html>not a zip</html>".to_vec()), "not a zip archive"),
        (Ok(wrapped_zip(&manifest(ID))), "demo is reserved"),
        (Ok(zip(&world(&[]))), "demo is reserved"),
        (Ok(zip(&[folder(&format!("{WRAPPER}/")), file(&format!("{WRAPPER}/init.lua"), b"return {}")])), "world.json"),
        (Ok(wrapped_zip(&manifest_with(|manifest| manifest["engines"]["graffitty"] = ">999.0.0".into()))), "incompatible"),
        (Ok(zip(&[folder("harbor/"), file("harbor/world.json", manifest("harbor").as_bytes()), file("harbor/camera.json", b"{}")])), "missing init.lua"),
    ];
    for (body, expected) in cases {
        let root = temp();
        let custom = root.0.join("worlds/custom");
        let (installer, _) = online(root.0.join("worlds"), body);
        let error = installer.import_url(ZIP_URL, |_, _| panic!("checked a failed download")).unwrap_err();
        assert!(error.to_string().contains(expected), "{expected}: {error}");
        assert!(!installer.status("harbor").installed && !installer.status(ID).installed);
        assert!(!custom.exists() || names(&custom).is_empty(), "{expected}: scratch remains");
    }
}

/// A personal world's published world.json and the zip its `dist` names.
const HARBOR_JSON: &str = "https://downloads.example.com/worlds/harbor/world.json";
const HARBOR_ZIP: &str = "https://downloads.example.com/worlds/harbor/harbor-1.0.0.zip";

/// An installer serving `routes` once each, recording every URL requested.
/// Any other URL, such as a thumbnail, fails like a missing file.
fn routed(worlds: PathBuf, routes: Vec<(&'static str, Vec<u8>)>) -> (Installer, Arc<Mutex<Vec<String>>>) {
    let requested = Arc::new(Mutex::new(Vec::new()));
    let log = requested.clone();
    let routes = Mutex::new(routes);
    let installer = Installer::with_source(worlds, DEMO, Box::new(move |url: &str| -> io::Result<Box<dyn Read + Send>> {
        log.lock().unwrap().push(url.to_owned());
        let mut routes = routes.lock().unwrap();
        let at = routes.iter().position(|(route, _)| *route == url).ok_or_else(not_found)?;
        Ok(Box::new(io::Cursor::new(routes.remove(at).1)))
    }));
    (installer, requested)
}

/// The requests in `log` other than thumbnails: what a preview or import downloaded.
fn fetched(log: &Mutex<Vec<String>>) -> Vec<String> {
    log.lock().unwrap().iter().filter(|url| !url.ends_with("/thumbnail.jpg")).cloned().collect()
}

/// `harbor` published at [`HARBOR_JSON`] for `archive`, edited by `edit`.
fn harbor_json(archive: &[u8], edit: impl FnOnce(&mut serde_json::Value)) -> Vec<u8> {
    published(&manifest("harbor"), HARBOR_ZIP, archive, edit).into_bytes()
}

#[test]
fn import_url_installs_a_published_world_json_after_verifying_its_download() {
    let root = temp();
    let custom = root.0.join("worlds/custom");
    let archive = wrapped_zip(&manifest("harbor"));
    let (installer, requested) = routed(root.0.join("worlds"), vec![(HARBOR_JSON, harbor_json(&archive, |_| {})), (HARBOR_ZIP, archive.clone())]);
    let id = installer
        .import_url(HARBOR_JSON, |id, staged| {
            assert_eq!(id, "harbor");
            assert_eq!(fs::read(staged.join("world.json")).unwrap(), manifest("harbor").as_bytes(), "the zip's own world.json");
            assert!(staged.join("init.lua").is_file());
            Ok(())
        })
        .unwrap();
    assert_eq!(id, "harbor");
    assert_eq!(fetched(&requested), [HARBOR_JSON, HARBOR_ZIP], "one manifest, then its download");
    assert_eq!(names(&custom), ["harbor"], "no scratch remains");
    assert!(installer.status("harbor").installed);
    assert_eq!(installer.manifest("harbor").unwrap().version, "1.0.0");
}

#[test]
fn a_published_world_json_that_does_not_match_its_download_installs_nothing() {
    let archive = wrapped_zip(&manifest("harbor"));
    let mut tampered = archive.clone();
    *tampered.last_mut().unwrap() ^= 1;
    let mut longer = archive.clone();
    longer.push(0);
    let other = |edit: fn(&mut serde_json::Value)| {
        let mut inner: serde_json::Value = serde_json::from_str(&manifest("harbor")).unwrap();
        edit(&mut inner);
        let zip = wrapped_zip(&inner.to_string());
        (harbor_json(&zip, |_| {}), zip)
    };
    let cases: Vec<((Vec<u8>, Vec<u8>), &str)> = vec![
        // The download is not what the world.json promised.
        ((harbor_json(&archive, |_| {}), tampered), "checksum mismatch"),
        ((harbor_json(&archive, |_| {}), archive[..archive.len() - 1].to_vec()), "stopped at"),
        ((harbor_json(&archive, |_| {}), longer), "larger than"),
        // The zip's own world.json must be the published one, less `dist`.
        (other(|m| m["id"] = "moon".into()), "world.json"),
        (other(|m| m["name"] = "Moon".into()), "world.json"),
        (other(|m| m["version"] = "1.0.1".into()), "world.json"),
        (other(|m| m["engines"]["graffitty"] = ">=0.0.1".into()), "world.json"),
    ];
    for ((json, zip), expected) in cases {
        let root = temp();
        let custom = root.0.join("worlds/custom");
        let (installer, requested) = routed(root.0.join("worlds"), vec![(HARBOR_JSON, json), (HARBOR_ZIP, zip)]);
        let error = installer.import_url(HARBOR_JSON, |_, _| panic!("checked an unverified world")).unwrap_err();
        assert!(error.to_string().contains(expected), "{expected}: {error}");
        assert!(!error.to_string().contains("example.com"), "{expected}: errors never quote a URL: {error}");
        assert_eq!(fetched(&requested).len(), 2, "{expected}");
        assert!(!installer.status("harbor").installed && !installer.status("moon").installed, "{expected}");
        assert!(!custom.exists() || names(&custom).is_empty(), "{expected}: scratch remains");
    }
}

#[test]
fn an_unusable_published_world_json_downloads_nothing() {
    let archive = wrapped_zip(&manifest("harbor"));
    type Edit = fn(&mut serde_json::Value);
    // `None`: any refusal; a missing `dist` may report a missing asset.
    let cases: Vec<(Edit, Option<io::ErrorKind>, &str)> = vec![
        (|r| drop(r.as_object_mut().unwrap().remove("dist")), None, "dist"),
        (|r| r["dist"]["sha256"] = "A".repeat(64).into(), Some(io::ErrorKind::InvalidData), "sha256"),
        (|r| r["dist"]["size"] = 0.into(), Some(io::ErrorKind::InvalidData), "size"),
        (|r| r["dist"]["url"] = "http://downloads.example.com/worlds/harbor/harbor-1.0.0.zip".into(), Some(io::ErrorKind::PermissionDenied), "https"),
        (|r| r["dist"]["url"] = "https://192.168.1.2/harbor.zip".into(), Some(io::ErrorKind::PermissionDenied), "private"),
        (|r| r["id"] = ID.into(), Some(io::ErrorKind::InvalidData), "demo is reserved"),
        (|r| r["id"] = "bistro".into(), Some(io::ErrorKind::InvalidData), "bistro is reserved"),
        (|r| r["id"] = "Harbor".into(), Some(io::ErrorKind::InvalidData), "1 to 48 lowercase letters"),
        (|r| r["version"] = "1.0".into(), Some(io::ErrorKind::InvalidData), "version"),
        (|r| r["engines"]["graffitty"] = ">999.0.0".into(), Some(io::ErrorKind::Unsupported), "incompatible"),
    ];
    for (edit, kind, expected) in cases {
        let root = temp();
        let worlds = root.0.join("worlds");
        let (installer, requested) = routed(worlds.clone(), vec![(HARBOR_JSON, harbor_json(&archive, edit)), (HARBOR_ZIP, archive.clone())]);
        let error = installer.import_url(HARBOR_JSON, |_, _| panic!("checked a refused world")).unwrap_err();
        if let Some(kind) = kind {
            assert_eq!(error.kind(), kind, "{expected}: {error}");
        }
        assert!(error.to_string().to_lowercase().contains(expected), "{expected}: {error}");
        assert_eq!(fetched(&requested), [HARBOR_JSON], "{expected}: never downloaded");
        assert!(!worlds.join("custom").exists() || names(&worlds.join("custom")).is_empty(), "{expected}: scratch remains");
        assert!(!installer.status("harbor").installed && !installer.status(ID).installed, "{expected}");
    }
}

/// `prepare_url` for a world.json link: a preview, never an install.
fn preview(installer: &Installer, url: &str) -> io::Result<Preview> {
    match installer.prepare_url(url, |_, _| unreachable!("a world.json link installs only once confirmed"))? {
        Prepared::Preview(preview) => Ok(preview),
        Prepared::Installed(id) => panic!("{url} installed {id} without a preview"),
    }
}

#[test]
fn prepare_url_previews_a_world_json_without_downloading_the_world() {
    let root = temp();
    let custom = root.0.join("worlds/custom");
    let archive = wrapped_zip(&manifest("harbor"));
    let (installer, requested) = routed(root.0.join("worlds"), vec![(HARBOR_JSON, harbor_json(&archive, |_| {})), (HARBOR_ZIP, archive.clone())]);
    let preview = preview(&installer, HARBOR_JSON).unwrap();
    // What the confirmation shows: name, version, download size and thumbnail.
    let release = &preview.release;
    assert_eq!((release.manifest.id.as_str(), release.manifest.name.as_str(), release.manifest.version.as_str()), ("harbor", "Harbor", "1.0.0"));
    assert_eq!(release.size, archive.len() as u64);
    assert_eq!(release.thumbnail_url, "https://downloads.example.com/worlds/harbor/thumbnail.jpg");
    assert_eq!(preview.thumbnail, None, "the host has no thumbnail: the preview shows none");
    assert_eq!(fetched(&requested), [HARBOR_JSON], "nothing else downloads before confirmation");
    assert!(!custom.exists() || names(&custom).is_empty(), "a preview installs nothing");
    assert!(!installer.status("harbor").installed && !installer.status("harbor").busy);

    let (tracked, progress) = installer.track_import();
    assert_eq!(progress.status().stage, Stage::Checking);
    let id = tracked
        .install_preview(&preview, |id, staged| {
            assert_eq!(progress.status().stage, Stage::Installing);
            assert_eq!(id, "harbor");
            assert!(staged.join("init.lua").is_file() && staged.join("world.json").is_file());
            Ok(())
        })
        .unwrap();
    let log = installer.shared.log.lock().unwrap();
    assert!(log.contains(&(Stage::Downloading, release.size, release.size)));
    assert!(log.iter().any(|&(stage, done, total)| stage == Stage::Extracting && done > 0 && done == total));
    drop(log);
    assert_eq!(id, "harbor");
    assert_eq!(fetched(&requested), [HARBOR_JSON, HARBOR_ZIP], "the confirmed preview downloads only its ZIP");
    assert_eq!(names(&custom), ["harbor"], "no scratch remains");
    assert!(installer.status("harbor").installed);
}

#[test]
fn a_preview_supplies_the_missing_installed_thumbnail() {
    let root = temp();
    let archive = wrapped_zip(&manifest("harbor"));
    let (installer, _) = routed(root.0.join("worlds"), vec![
        (HARBOR_JSON, harbor_json(&archive, |_| {})), (HARBOR_ZIP, archive),
        ("https://downloads.example.com/worlds/harbor/thumbnail.jpg", b"preview".to_vec()),
    ]);
    let preview = preview(&installer, HARBOR_JSON).unwrap();
    installer.install_preview(&preview, |_, _| Ok(())).unwrap();
    assert_eq!(fs::read(installer.custom_folder("harbor").unwrap().join("thumbnail.jpg")).unwrap(), b"preview");
}

#[test]
fn a_confirmed_preview_still_verifies_its_download_and_never_replaces_a_world() {
    let archive = wrapped_zip(&manifest("harbor"));
    let mut tampered = archive.clone();
    *tampered.last_mut().unwrap() ^= 1;
    for (served, expected) in [(tampered, "checksum mismatch"), (archive[..archive.len() - 1].to_vec(), "stopped at")] {
        let root = temp();
        let custom = root.0.join("worlds/custom");
        let (installer, _) = routed(root.0.join("worlds"), vec![(HARBOR_JSON, harbor_json(&archive, |_| {})), (HARBOR_ZIP, served)]);
        let preview = preview(&installer, HARBOR_JSON).unwrap();
        let error = installer.install_preview(&preview, |_, _| panic!("checked an unverified world")).unwrap_err();
        assert!(error.to_string().contains(expected), "{expected}: {error}");
        assert!(!error.to_string().contains("example.com"), "{expected}: errors never quote a URL: {error}");
        assert!(!installer.status("harbor").installed, "{expected}");
        assert!(!custom.exists() || names(&custom).is_empty(), "{expected}: scratch remains");
    }

    // The same id installed between preview and confirmation stays.
    let root = temp();
    let custom = root.0.join("worlds/custom");
    let (installer, requested) = routed(root.0.join("worlds"), vec![(HARBOR_JSON, harbor_json(&archive, |_| {})), (HARBOR_ZIP, archive.clone())]);
    let preview = preview(&installer, HARBOR_JSON).unwrap();
    installer.import_zip(&local_zip(&root, &custom_zip("harbor")), |_, _| Ok(())).unwrap();
    let error = installer.install_preview(&preview, |_, _| panic!("checked a duplicate")).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");
    assert_eq!(fetched(&requested), [HARBOR_JSON], "a duplicate never downloads");
    assert_eq!(names(&custom), ["harbor"]);
}

#[test]
fn prepare_url_refuses_before_any_download() {
    let archive = wrapped_zip(&manifest("harbor"));
    // An unsafe link is refused before any request at all.
    for url in ["http://downloads.example.com/worlds/harbor/world.json", "https://192.168.1.2/world.json", "https://user:secret@downloads.example.com/world.json"] {
        let root = temp();
        let (installer, requested) = routed(root.0.join("worlds"), vec![]);
        let error = preview(&installer, url).unwrap_err();
        assert!(matches!(error.kind(), io::ErrorKind::PermissionDenied | io::ErrorKind::InvalidInput), "{url}: {error}");
        assert!(!error.to_string().contains("secret"), "{url}: {error}");
        assert!(requested.lock().unwrap().is_empty(), "{url}");
    }
    type Edit = fn(&mut serde_json::Value);
    let cases: [(Edit, &str); 4] = [
        (|r| r["id"] = ID.into(), "demo is reserved"),
        (|r| r["dist"]["sha256"] = "A".repeat(64).into(), "sha256"),
        (|r| r["engines"]["graffitty"] = ">999.0.0".into(), "incompatible"),
        (|r| r["presets"] = serde_json::json!([{"id": "night", "name": "Night", "entry": "../init.lua"}]), "preset"),
    ];
    for (edit, expected) in cases {
        let root = temp();
        let worlds = root.0.join("worlds");
        let (installer, requested) = routed(worlds.clone(), vec![(HARBOR_JSON, harbor_json(&archive, edit)), (HARBOR_ZIP, archive.clone())]);
        let error = preview(&installer, HARBOR_JSON).unwrap_err();
        assert!(error.to_string().to_lowercase().contains(expected), "{expected}: {error}");
        assert_eq!(fetched(&requested), [HARBOR_JSON], "{expected}: never downloaded");
        assert!(!worlds.join("custom").exists() || names(&worlds.join("custom")).is_empty(), "{expected}");
    }
}

#[test]
fn a_download_stops_past_its_bound() {
    let root = temp();
    let body = || Box::new(io::Cursor::new(vec![1u8; 10])) as Box<dyn Read + Send>;
    let no_cancel = AtomicBool::new(false);
    save_bounded(body(), &root.0.join("exact"), 10, &root.0, &Progress::default(), &no_cancel).unwrap();
    assert_eq!(fs::read(root.0.join("exact")).unwrap(), [1; 10]);
    let error = save_bounded(body(), &root.0.join("over"), 9, &root.0, &Progress::default(), &no_cancel).unwrap_err();
    assert!(error.to_string().contains("larger than"), "{error}");
    // Never writes through an existing path.
    let error = save_bounded(body(), &root.0.join("exact"), 10, &root.0, &Progress::default(), &no_cancel).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
    // Honour cancellation before writing.
    let cancelled_flag = AtomicBool::new(true);
    let error = save_bounded(body(), &root.0.join("cancelled"), 10, &root.0, &Progress::default(), &cancelled_flag).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Interrupted);
    assert!(!root.0.join("cancelled").exists());
}

#[test]
fn only_public_addresses_are_reachable() {
    let public = ["8.8.8.8", "1.1.1.1", "140.82.112.3", "172.15.255.255", "172.32.0.1", "100.63.255.255", "100.128.0.1", "2606:4700::1111", "2001:4860:4860::8888", "::ffff:8.8.8.8", "64:ff9b::808:808"];
    for ip in public {
        assert!(public::public_ip(ip.parse().unwrap()), "{ip}");
    }
    let private = [
        "0.0.0.0", "0.1.2.3", "127.0.0.1", "127.255.255.254", "10.1.2.3", "172.16.0.1", "172.31.255.255", "192.168.0.1", "169.254.169.254",
        "100.64.0.1", "100.127.255.255", "192.0.0.8", "192.0.2.1", "198.18.0.1", "198.51.100.7", "203.0.113.9", "224.0.0.1", "240.0.0.1",
        "255.255.255.255", "::", "::1", "::127.0.0.1", "fc00::1", "fd12:3456::1", "fe80::1", "fec0::1", "ff02::1", "::ffff:10.0.0.1",
        "::ffff:127.0.0.1", "64:ff9b::7f00:1", "2002:c0a8:101::1", "2001:db8::1", "2001::1",
    ];
    for ip in private {
        assert!(!public::public_ip(ip.parse().unwrap()), "{ip}");
    }
}

#[test]
fn redirects_resolve_against_the_current_url_and_are_checked() {
    let from = "https://a.example.com:8443/x/y.zip?token=secret";
    for (location, expected) in [
        ("/z.zip", "https://a.example.com:8443/z.zip"),
        ("z.zip", "https://a.example.com:8443/x/z.zip"),
        ("//b.example.com/q", "https://b.example.com/q"),
        ("https://c.example.com/r?u=http://localhost/", "https://c.example.com/r?u=http://localhost/"),
        ("/s?next=https://c.example.com", "https://a.example.com:8443/s?next=https://c.example.com"),
    ] {
        assert_eq!(public::redirect(from, location).unwrap(), expected, "{location}");
    }
    for location in ["http://c.example.com/r", "https://127.0.0.1/r", "https://u:secret@c.example.com/r", "https://localhost/r", "//10.0.0.1/r"] {
        let error = public::redirect(from, location).unwrap_err();
        let message = error.to_string();
        assert!(message.starts_with("redirect refused"), "{location}: {message}");
        assert!(!message.contains("example") && !message.contains("secret"), "{location}: {message}");
    }
}

#[test]
fn catalog_refresh_reuses_the_downloaded_thumbnail_offline() {
    let root = temp();
    let worlds = root.0.join("worlds");
    let body = metadata(&zip(&world(&[])), |_| {});
    let (online, _) = routed(worlds.clone(), vec![(MANIFEST_URL, body.into_bytes()), (THUMBNAIL, b"image".to_vec())]);
    online.refresh(ID);
    assert!(!settle(&online, ID).error);
    assert_eq!(online.catalog_thumbnail(ID).unwrap().as_slice(), b"image");
    let (reopened, _) = routed(worlds, vec![]);
    reopened.refresh(ID);
    assert!(!settle(&reopened, ID).error);
    assert_eq!(reopened.catalog_thumbnail(ID).unwrap().as_slice(), b"image");
}

#[test]
fn installed_manifest_text_preserves_author_fields_and_spacing() {
    let root = temp();
    let installer = offline(root.0.join("worlds"));
    let json = format!("  {}\n", manifest_with(|m| m["credits"] = "Harbor artists".into()));
    installer.import_zip(&local_zip(&root, &wrapped_zip(&json)), |_, _| Ok(())).unwrap();
    assert_eq!(installer.manifest_text("harbor").as_deref(), Some(json.as_str()));
    assert_eq!(installer.manifest_text("../harbor"), None);
    installer.remove_custom("harbor").unwrap();
    assert_eq!(installer.manifest_text("harbor"), None);
}

#[test]
fn refresh_preserves_prior_install_and_removal_errors() {
    let root = temp();
    let worlds = root.0.join("worlds");
    let broken = Item { crc: Some(0), ..file("demo/assets/last.png", b"bad crc") };
    let archive = zip(&world(&[broken]));
    let installer = installer(worlds.clone(), archive);

    installer.install(ID);
    assert!(settle(&installer, ID).error);
    assert!(!installer.removal_failed(ID));

    // Reopening the dialog runs refresh; it must keep the prior install error intact.
    installer.refresh(ID);
    assert!(settle(&installer, ID).error);
    assert!(!installer.removal_failed(ID));
    assert!(installer.last_error(ID).is_some());

    // A failed removal records remove_error and survives subsequent refreshes until cleared.
    let target = installer.shared.target(ID).unwrap();
    finish(
        &installer.shared,
        &target,
        Work::Remove,
        Err(io::Error::new(io::ErrorKind::PermissionDenied, "locked")),
    );
    assert!(installer.status(ID).error);
    assert!(installer.removal_failed(ID));

    installer.refresh(ID);
    assert!(settle(&installer, ID).error);
    assert!(installer.removal_failed(ID));

    installer.remove(ID);
    assert!(!settle(&installer, ID).error);
    assert!(!installer.removal_failed(ID));
}

#[test]
fn cancel_stops_active_jobs_without_deleting_an_installed_world() {
    // Cancelling an active install stops it cleanly without entering Removing or recording an error.
    let root = temp();
    let worlds = root.0.join("worlds");
    let archive = zip(&world(&[]));
    let half = archive.len() as u64 / 2;
    let server = serve(worlds.clone(), metadata(&archive, |_| {}), archive.clone(), Gate::HalfDownload);
    server.installer.install(ID);
    wait_until(&server.installer, |status| status.bytes == half);
    assert!(server.installer.cancel(ID));
    server.release.send(()).unwrap();
    assert_eq!(settle(&server.installer, ID), Status::default());
    assert_eq!(stages(&server.installer), [Stage::Checking, Stage::Downloading]);
    assert!(!worlds.exists() || names(&worlds).is_empty());

    // A late cancel after installation finished never starts a removal.
    let installed_root = temp();
    let installed_worlds = installed_root.0.join("worlds");
    let done = installer(installed_worlds.clone(), archive.clone());
    done.install(ID);
    assert!(settle(&done, ID).installed);
    assert!(!done.cancel(ID));
    assert!(done.status(ID).installed);
    assert_eq!(names(&installed_worlds), [ID]);

    // Cancelling an active refresh stops before fetching the thumbnail and never runs Removing.
    let refresh_root = temp();
    let refresh_worlds = refresh_root.0.join("worlds");
    let (release, wait) = mpsc::channel();
    let wait = Mutex::new(Some(wait));
    let thumb_hits = Arc::new(AtomicUsize::new(0));
    let thumb_hits_bg = thumb_hits.clone();
    let body = metadata(&archive, |_| {}).into_bytes();
    let refresh_installer = Installer::with_source(
        refresh_worlds,
        DEMO,
        Box::new(move |url: &str| match url {
            MANIFEST_URL => Ok(Box::new(Gated {
                data: body.clone(),
                at: 0,
                gate_at: 0,
                release: wait.lock().unwrap().take(),
            }) as Box<dyn Read + Send>),
            THUMBNAIL => {
                thumb_hits_bg.fetch_add(1, Ordering::Relaxed);
                Ok(Box::new(io::Cursor::new(b"image".to_vec())) as Box<dyn Read + Send>)
            }
            _ => panic!("unexpected URL {url}"),
        }),
    );
    refresh_installer.refresh(ID);
    assert_eq!(refresh_installer.status(ID).stage, Stage::Checking);
    assert!(refresh_installer.cancel(ID));
    let _ = release.send(());
    assert_eq!(settle(&refresh_installer, ID), Status::default());
    assert_eq!(thumb_hits.load(Ordering::Relaxed), 0);
    assert_eq!(stages(&refresh_installer), [Stage::Checking]);
}

mod protected_imports {
    use super::*;
    use std::io::Cursor;

    fn protected(encrypt_manifest: bool) -> Vec<u8> {
        let mut writer = ::zip::ZipWriter::new(Cursor::new(Vec::new()));
        for item in custom_items("harbor", &[]).into_iter().skip(1) {
            let mut options = ::zip::write::SimpleFileOptions::default()
                .compression_method(::zip::CompressionMethod::Deflated);
            if encrypt_manifest || !item.name.ends_with("world.json") {
                options = options.with_aes_encryption(::zip::AesMode::Aes256, " 비밀 ");
            }
            writer.start_file(item.name, options).unwrap();
            writer.write_all(&item.data).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    #[test]
    fn retry_keeps_the_verified_download_and_never_installs_partial_files() {
        for encrypt_manifest in [false, true] {
            let dir = temp();
            let bytes = protected(encrypt_manifest);
            let (installer, requests) = routed(
                dir.0.clone(),
                vec![
                    (HARBOR_JSON, harbor_json(&bytes, |_| {})),
                    (HARBOR_ZIP, bytes),
                ],
            );
            let pending = installer
                .import_url(HARBOR_JSON, |_, _| unreachable!())
                .unwrap_err()
                .downcast::<LockedArchive>()
                .unwrap();
            assert!(!pending.retry);
            let pending = installer
                .unlock(pending, "wrong", |_, _| unreachable!())
                .unwrap_err()
                .downcast::<LockedArchive>()
                .unwrap();
            assert!(pending.retry);
            assert_eq!(names(&dir.0.join("custom")).len(), 1);
            let id = installer
                .unlock(pending, " 비밀 ", |_, path| {
                    assert_eq!(fs::read(path.join("init.lua"))?, b"return {}");
                    Ok(())
                })
                .unwrap();
            assert_eq!(id, "harbor");
            assert_eq!(names(&dir.0.join("custom")), ["harbor"]);
            assert_eq!(fetched(&requests), [HARBOR_JSON, HARBOR_ZIP]);
        }
    }

    #[test]
    fn cancelling_releases_the_download_and_keeps_local_files() {
        let dir = temp();
        let bytes = protected(true);
        let path = dir.0.join("local.zip");
        fs::write(&path, &bytes).unwrap();
        let (installer, _) = routed(dir.0.clone(), vec![(HARBOR_ZIP, bytes)]);
        drop(
            installer
                .import_url(HARBOR_ZIP, |_, _| unreachable!())
                .unwrap_err()
                .downcast::<LockedArchive>()
                .unwrap(),
        );
        assert!(names(&dir.0.join("custom")).is_empty());
        drop(
            installer
                .import_zip(&path, |_, _| unreachable!())
                .unwrap_err()
                .downcast::<LockedArchive>()
                .unwrap(),
        );
        assert!(path.is_file());
    }

    fn tarball(extra: Option<(&str, tar::EntryType)>) -> Vec<u8> {
        let mut tar = tar::Builder::new(Vec::new());
        for item in custom_items("harbor", &[]).into_iter().skip(1) {
            let mut header = tar::Header::new_gnu();
            header.set_size(item.data.len() as u64);
            tar.append_data(&mut header, item.name, &item.data[..])
                .unwrap();
        }
        if let Some((path, kind)) = extra {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(kind);
            header.set_size(0);
            tar.append_data(&mut header, path, io::empty()).unwrap();
        }
        zstd::encode_all(&tar.into_inner().unwrap()[..], 1).unwrap()
    }

    #[test]
    fn tar_zst_from_a_link_and_local_picker() {
        let bytes = tarball(None);
        let dir = temp();
        let (installer, _) = routed(dir.0.clone(), vec![(HARBOR_ZIP, bytes.clone())]);
        assert_eq!(
            installer.import_url(HARBOR_ZIP, |_, _| Ok(())).unwrap(),
            "harbor"
        );
        let path = dir.0.join("local.tar.zst");
        fs::write(&path, bytes).unwrap();
        let (other, _) = routed(dir.0.join("other"), vec![]);
        other
            .import_zip(&path, |_, dir| {
                assert_eq!(fs::read(dir.join("init.lua"))?, b"return {}");
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn bad_tarballs_leave_no_staging_directory() {
        let dir = temp();
        let (installer, _) = routed(dir.0.join("worlds"), vec![]);
        let path = dir.0.join("bad.tar.zst");
        let mut short = tarball(None);
        short.pop();
        for bytes in [
            short,
            tarball(Some(("other/file", tar::EntryType::Regular))),
            tarball(Some(("harbor/INIT.lua", tar::EntryType::Regular))),
            tarball(Some(("harbor/link", tar::EntryType::Symlink))),
        ] {
            fs::write(&path, bytes).unwrap();
            assert!(installer.import_zip(&path, |_, _| unreachable!()).is_err());
        }
        assert!(!dir.0.join("worlds").exists());
    }

    fn large_tarball() -> Vec<u8> {
        let mut tar = tar::Builder::new(Vec::new());
        for item in custom_items("harbor", &[]).into_iter().skip(1) {
            let mut header = tar::Header::new_gnu();
            header.set_size(item.data.len() as u64);
            tar.append_data(&mut header, item.name, &item.data[..]).unwrap();
        }
        // Incompressible pseudo-random payload so compressed stream spans multiple reads.
        let mut state = 0x1234_5678_9abc_def0u64;
        let payload: Vec<u8> = (0..400_000)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                state as u8
            })
            .collect();
        let mut header = tar::Header::new_gnu();
        header.set_size(payload.len() as u64);
        tar.append_data(&mut header, "harbor/blob.bin", &payload[..]).unwrap();
        zstd::encode_all(&tar.into_inner().unwrap()[..], 1).unwrap()
    }

    #[test]
    fn tar_zst_verification_reports_progress_and_honors_cancel() {
        let bytes = large_tarball();
        let packed = bytes.len() as u64;
        assert!(packed > 256 << 10, "compressed payload must span multiple reads");
        let dir = temp();
        let path = dir.0.join("large.tar.zst");
        fs::write(&path, &bytes).unwrap();

        let installer = offline(dir.0.join("worlds"));
        let (tracked, progress) = installer.track_import();
        assert_eq!(tracked.import_zip(&path, |_, _| Ok(())).unwrap(), "harbor");
        assert!(!progress.is_cancelled());
        let log = installer.shared.log.lock().unwrap();
        let verifying: Vec<_> = log
            .iter()
            .filter(|(stage, _, _)| *stage == Stage::Verifying)
            .copied()
            .collect();
        assert!(verifying.contains(&(Stage::Verifying, 0, packed)), "{verifying:?}");
        assert!(
            verifying.iter().any(|&(_, done, total)| total == packed && done > 0 && done < packed),
            "expected intermediate verifying progress: {verifying:?}"
        );
        assert_eq!(verifying.last(), Some(&(Stage::Verifying, packed, packed)));
        drop(log);

        // Pass-1 verification stops promptly when cancelled mid-scan.
        let cancel = AtomicBool::new(false);
        let stopped_at = std::cell::Cell::new(0u64);
        let error = archive::Archive::open(&path, None, MAX_UNPACKED, &cancel, &|done| {
            if done > 0 && !cancel.swap(true, Ordering::Relaxed) {
                stopped_at.set(done);
            }
        })
        .err()
        .expect("cancelled during pass-1 scan");
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert!(
            (1..packed).contains(&stopped_at.get()),
            "expected stop before EOF ({packed}), got {}",
            stopped_at.get()
        );
    }

    #[test]
    fn tracked_personal_imports_stop_on_cancel_without_installing() {
        // 1. Cancel direct URL download in save_bounded.
        let root = temp();
        let archive = wrapped_zip(&manifest("harbor"));
        let half = archive.len() / 2;
        let (release_tx, release_rx) = mpsc::channel();
        let release_rx = Mutex::new(Some(release_rx));
        let served = archive.clone();
        let installer = Installer::with_source(
            root.0.join("worlds"),
            DEMO,
            Box::new(move |url: &str| {
                assert_eq!(url, HARBOR_ZIP);
                Ok(Box::new(Gated {
                    data: served.clone(),
                    at: 0,
                    gate_at: half,
                    release: release_rx.lock().unwrap().take(),
                }) as Box<dyn Read + Send>)
            }),
        );
        let (tracked, progress) = installer.track_import();
        let handle = std::thread::spawn(move || tracked.prepare_url(HARBOR_ZIP, |_, _| unreachable!()));
        let deadline = Instant::now() + Duration::from_secs(10);
        while progress.status().bytes < half as u64 {
            assert!(Instant::now() < deadline, "download never reached gate");
            std::thread::sleep(Duration::from_millis(2));
        }
        progress.cancel();
        let _ = release_tx.send(());
        let error = handle.join().unwrap().unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        let custom = root.0.join("worlds/custom");
        assert!(!custom.exists() || names(&custom).is_empty());

        // 2. Cancel preview download in install_preview (save_verified).
        let root = temp();
        let json = harbor_json(&archive, |_| {});
        let (release_tx, release_rx) = mpsc::channel();
        let release_rx = Mutex::new(Some(release_rx));
        let served = archive.clone();
        let installer = Installer::with_source(
            root.0.join("worlds"),
            DEMO,
            Box::new(move |url: &str| match url {
                HARBOR_JSON => Ok(Box::new(io::Cursor::new(json.clone())) as Box<dyn Read + Send>),
                HARBOR_ZIP => Ok(Box::new(Gated {
                    data: served.clone(),
                    at: 0,
                    gate_at: half,
                    release: release_rx.lock().unwrap().take(),
                }) as Box<dyn Read + Send>),
                _ => Err(not_found()),
            }),
        );
        let preview = preview(&installer, HARBOR_JSON).unwrap();
        let (tracked, progress) = installer.track_import();
        let handle = std::thread::spawn(move || tracked.install_preview(&preview, |_, _| unreachable!()));
        let deadline = Instant::now() + Duration::from_secs(10);
        while progress.status().bytes < half as u64 {
            assert!(Instant::now() < deadline, "preview download never reached gate");
            std::thread::sleep(Duration::from_millis(2));
        }
        progress.cancel();
        let _ = release_tx.send(());
        let error = handle.join().unwrap().unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        let custom = root.0.join("worlds/custom");
        assert!(!custom.exists() || names(&custom).is_empty());

        // 3. Cancel local archive import before/during import_zip.
        let root = temp();
        let path = local_zip(&root, &archive);
        let installer = offline(root.0.join("worlds"));
        let (tracked, progress) = installer.track_import();
        progress.cancel();
        let error = tracked.import_zip(&path, |_, _| unreachable!()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        let custom = root.0.join("worlds/custom");
        assert!(!custom.exists() || names(&custom).is_empty());
    }
}
