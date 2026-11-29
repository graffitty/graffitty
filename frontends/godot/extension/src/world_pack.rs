//! The file list of a Godot resource pack (`.pck`), read before mounting,
//! and the identity of its bytes.
//!
//! Result: the world loader can refuse a pack that would place files outside
//! its own `res://worlds/<id>/` folder, or shadow another mounted pack, before
//! Godot mounts it (mounted packs cannot be unmounted), and can tell when a
//! mounted pack's file changed on disk.
//!
//! - [`snapshot`] gives the loader its own copy of a pack to read and mount,
//!   so a reinstall or an in-place write cannot change the bytes it checked.
//!   It reads only the directory: no hash on the caller's thread.
//! - [`hash_start`] / [`hash_poll`] hash a whole file on a worker thread.
use anyhow::{Context, Result, bail, ensure};
use godot::prelude::*;
use sha2::{Digest, Sha256};
use std::io::{Read, Seek, SeekFrom};

const MAGIC: &[u8; 4] = b"GDPC";
/// `PACK_DIR_ENCRYPTED`: the directory itself cannot be read without a key.
const DIRECTORY_ENCRYPTED: u32 = 1;

/// The pack's `res://` paths and recorded MD5s, in directory order, and the
/// SHA-256 of the whole pack file: any changed byte (a payload, the file
/// base, an alignment) changes it, whatever the length and timestamp.
pub struct Contents { pub paths: Vec<String>, pub md5: Vec<String>, pub fingerprint: String }

/// Every `res://` path a pack holds, in directory order.
pub fn pack_paths(file: impl Read + Seek) -> Result<Vec<String>> {
    Ok(pack_contents(file)?.paths)
}

pub fn pack_contents(mut file: impl Read + Seek) -> Result<Contents> {
    let (paths, md5) = pack_directory(&mut file)?;
    Ok(Contents { paths, md5, fingerprint: content_hash(file)? })
}

/// The pack's `res://` paths and recorded MD5s, in directory order.
pub fn pack_directory(mut file: impl Read + Seek) -> Result<(Vec<String>, Vec<String>)> {
    let mut magic = [0u8; 4];
    file.read_exact(&mut magic).context("Not a resource pack")?;
    ensure!(&magic == MAGIC, "Not a Godot resource pack");
    let format = u32_at(&mut file)?;
    ensure!((2..=4).contains(&format), "Unsupported resource pack format {format}");
    for _ in 0..3 { u32_at(&mut file)?; } // Engine version.
    let flags = u32_at(&mut file)?;
    ensure!(flags & DIRECTORY_ENCRYPTED == 0, "Encrypted resource packs are not supported");
    u64_at(&mut file)?; // File base.
    if format >= 3 {
        let directory = u64_at(&mut file)?;
        file.seek(SeekFrom::Start(directory))?;
    } else {
        file.seek(SeekFrom::Current(16 * 4))?; // Reserved.
    }
    let count = u32_at(&mut file)?;
    ensure!(count <= 1_000_000, "Resource pack lists too many files");
    let mut paths = Vec::with_capacity(count as usize);
    let mut md5 = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let length = u32_at(&mut file)? as usize;
        ensure!(length <= 4096, "Resource pack path is too long");
        let mut name = vec![0u8; length];
        file.read_exact(&mut name)?;
        let name = String::from_utf8(name.into_iter().take_while(|b| *b != 0).collect()).context("Resource pack path")?;
        let mut entry = [0u8; 8 + 8 + 16 + 4]; // Offset, size, MD5, flags.
        file.read_exact(&mut entry)?;
        md5.push(entry[16..32].iter().map(|b| format!("{b:02x}")).collect::<String>());
        if name.contains("..") { bail!("Resource pack path escapes its root: {name}"); }
        paths.push(if name.starts_with("res://") { name } else { format!("res://{name}") });
    }
    Ok((paths, md5))
}

/// SHA-256 of the whole stream, in hex.
fn content_hash(mut file: impl Read + Seek) -> Result<String> {
    file.seek(SeekFrom::Start(0))?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 { break; }
        hash.update(&buffer[..read]);
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// A cheap identity of the file at `path`: on Unix device, inode, size, and
/// modification and status-change times. Rewriting or replacing the file
/// changes it; `touch` cannot restore a status-change time. On Windows, size
/// and the write and creation times.
pub fn file_stamp(path: &std::path::Path) -> Result<String> {
    Ok(stamp_of(&std::fs::metadata(path)?))
}

fn stamp_of(meta: &std::fs::Metadata) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        format!("{}:{}:{}:{}.{}:{}.{}", meta.dev(), meta.ino(), meta.size(), meta.mtime(), meta.mtime_nsec(), meta.ctime(), meta.ctime_nsec())
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        format!("{}:{}:{}", meta.file_size(), meta.last_write_time(), meta.creation_time())
    }
    #[cfg(not(any(unix, windows)))]
    {
        format!("{}:{:?}", meta.len(), meta.modified().ok())
    }
}

/// This process's own copy of a pack, read once.
pub struct Snapshot { pub path: std::path::PathBuf, pub stamp: String, pub source_stamp: String, pub paths: Vec<String>, pub md5: Vec<String> }

/// Copies `source` into `directory` and reads that copy's directory. The copy
/// is independent of `source`: a copy-on-write clone where the file system
/// has one (APFS clonefile, Linux FICLONE), else, unless `clone_only`, a full
/// copy (another volume, Windows). Neither touches `source`, whose stamp is
/// compared before and after. `Ok(None)`: only a full copy would do, and
/// `clone_only` was asked (the caller copies on a worker, [`snapshot_start`]).
pub fn snapshot(source: &std::path::Path, directory: &std::path::Path, clone_only: bool) -> Result<Option<Snapshot>> {
    std::fs::create_dir_all(directory).context("Cannot create the world pack folder")?;
    let before = file_stamp(source).context("Cannot open the world pack")?;
    let stem = source.file_stem().and_then(|s| s.to_str()).unwrap_or("world");
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let path = directory.join(format!("{stem}-{nanos}.pck"));
    let made = if clone_or_copy(source, &path, true).context("Cannot copy the world pack")? { true } else if clone_only { false } else {
        clone_or_copy(source, &path, false).context("Cannot copy the world pack")?
    };
    if !made { return Ok(None); }
    let checked = (|| {
        ensure!(file_stamp(source)? == before, "The world pack changed while it was read; try again");
        let file = std::fs::File::open(&path)?;
        let stamp = stamp_of(&file.metadata()?);
        let (paths, md5) = pack_directory(std::io::BufReader::new(file))?;
        Ok(Snapshot { path: path.clone(), stamp, source_stamp: before.clone(), paths, md5 })
    })();
    if checked.is_err() { let _ = std::fs::remove_file(&path); }
    checked.map(Some)
}

/// A copy-on-write clone of `source` at `destination` (`clone`), or a full
/// copy. `Ok(false)`: no clone on this file system; nothing was left behind.
fn clone_or_copy(source: &std::path::Path, destination: &std::path::Path, clone: bool) -> Result<bool> {
    if !clone {
        std::fs::copy(source, destination)?;
        return Ok(true);
    }
    #[cfg(target_os = "macos")]
    {
        // clonefile(2) through std::fs::copy's first attempt is not
        // observable, so ask for the clone directly.
        use std::os::unix::ffi::OsStrExt;
        let from = std::ffi::CString::new(source.as_os_str().as_bytes())?;
        let to = std::ffi::CString::new(destination.as_os_str().as_bytes())?;
        unsafe extern "C" { fn clonefile(src: *const std::ffi::c_char, dst: *const std::ffi::c_char, flags: u32) -> i32; }
        // SAFETY: both are NUL-terminated paths that outlive the call.
        return Ok(unsafe { clonefile(from.as_ptr(), to.as_ptr(), 0) } == 0);
    }
    #[cfg(target_os = "linux")]
    {
        let from = std::fs::File::open(source)?;
        let to = std::fs::File::create_new(destination)?;
        if rustix::fs::ioctl_ficlone(&to, &from).is_ok() { return Ok(true); }
        drop(to);
        std::fs::remove_file(destination)?;
        return Ok(false);
    }
    #[allow(unreachable_code)]
    Ok(false)
}

type SnapshotResult = std::sync::Arc<std::sync::Mutex<Option<Result<Snapshot, String>>>>;

fn snapshot_jobs() -> &'static std::sync::Mutex<std::collections::HashMap<i64, SnapshotResult>> {
    static JOBS: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<i64, SnapshotResult>>> = std::sync::OnceLock::new();
    JOBS.get_or_init(Default::default)
}

/// [`snapshot`] with a full copy allowed, on a worker thread.
pub fn snapshot_start(source: std::path::PathBuf, directory: std::path::PathBuf) -> i64 {
    let id = next_job();
    let result: SnapshotResult = Default::default();
    snapshot_jobs().lock().unwrap().insert(id, result.clone());
    std::thread::spawn(move || {
        let made = snapshot(&source, &directory, false).and_then(|copy| copy.context("No copy was made"));
        *result.lock().unwrap() = Some(made.map_err(|e| format!("{e:#}")));
    });
    id
}

/// `None` while copying; then the snapshot once, and the job ends.
pub fn snapshot_poll(id: i64) -> Option<Result<Snapshot, String>> {
    let mut jobs = snapshot_jobs().lock().unwrap();
    let Some(job) = jobs.get(&id) else { return Some(Err("Unknown copy job".into())) };
    let done = job.lock().unwrap().take();
    if done.is_some() { jobs.remove(&id); }
    done
}

fn next_job() -> i64 {
    static NEXT: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// This launch's folder for pack copies under `root`, made once and locked
/// for the life of the process (a `.lock` file). Folders whose lock nobody
/// holds belong to runs that ended (a reused process id cannot hold them)
/// and are removed first.
static FOLDER: std::sync::Mutex<Option<(std::path::PathBuf, std::fs::File)>> = std::sync::Mutex::new(None);

pub fn copies_folder(root: &std::path::Path) -> Result<std::path::PathBuf> {
    let mut folder = FOLDER.lock().unwrap();
    if let Some((path, _)) = folder.as_ref() { if path.starts_with(root) { return Ok(path.clone()); } }
    prune_copies(root);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let path = root.join(format!("{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&path).context("Cannot create the world pack folder")?;
    let lock = std::fs::File::create(path.join(".lock"))?;
    lock.lock().context("Cannot lock the world pack folder")?;
    *folder = Some((path.clone(), lock));
    Ok(path)
}

/// Removes the copy folders under `root` that no running launch holds.
pub fn prune_copies(root: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(root) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() { continue; }
        let lock = path.join(".lock");
        let free = match std::fs::File::options().write(true).open(&lock) {
            Ok(file) => file.try_lock().is_ok(),
            // A folder still being made has no lock for a moment: only an old one goes.
            Err(_) => entry.metadata().and_then(|m| m.modified()).ok()
                .and_then(|t| t.elapsed().ok()).is_some_and(|age| age > std::time::Duration::from_secs(60)),
        };
        if free { let _ = std::fs::remove_dir_all(&path); }
    }
}

/// Removes this launch's copy folder (on a clean exit). Mounted copies stay
/// readable where the platform allows deleting open files; elsewhere the
/// next launch removes what is left.
pub fn remove_copies() {
    if let Some((path, lock)) = FOLDER.lock().unwrap().take() {
        drop(lock);
        let _ = std::fs::remove_dir_all(path);
    }
}

/// The `res://` paths and recorded MD5s of the pack at `path`, read in
/// place (its directory only: cheap).
pub fn directory_of(path: &std::path::Path) -> Result<(Vec<String>, Vec<String>)> {
    pack_directory(std::io::BufReader::new(std::fs::File::open(path).context("Cannot open the world pack")?))
}

type HashResult = std::sync::Arc<std::sync::Mutex<Option<Result<(String, String), String>>>>;

fn jobs() -> &'static std::sync::Mutex<std::collections::HashMap<i64, HashResult>> {
    static JOBS: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<i64, HashResult>>> = std::sync::OnceLock::new();
    JOBS.get_or_init(Default::default)
}

/// Starts hashing the whole file at `path` on a worker thread.
pub fn hash_start(path: std::path::PathBuf) -> i64 {
    let id = next_job();
    let result: HashResult = Default::default();
    jobs().lock().unwrap().insert(id, result.clone());
    std::thread::spawn(move || {
        let hashed = (|| -> Result<(String, String)> {
            let file = std::fs::File::open(&path).context("Cannot open the world pack")?;
            let before = stamp_of(&file.metadata()?);
            let fingerprint = content_hash(std::io::BufReader::new(&file))?;
            ensure!(stamp_of(&file.metadata()?) == before, "The world pack changed while it was hashed");
            Ok((fingerprint, before))
        })();
        *result.lock().unwrap() = Some(hashed.map_err(|e| format!("{e:#}")));
    });
    id
}

/// Forgets a job nobody will poll; its thread finishes into nothing.
pub fn job_cancel(id: i64) {
    jobs().lock().unwrap().remove(&id);
    snapshot_jobs().lock().unwrap().remove(&id);
}

/// `None` while hashing; then `(fingerprint, stamp)` once, and the job ends.
pub fn hash_poll(id: i64) -> Option<Result<(String, String), String>> {
    let mut jobs = jobs().lock().unwrap();
    let Some(job) = jobs.get(&id) else { return Some(Err("Unknown hash job".into())) };
    let done = job.lock().unwrap().take();
    if done.is_some() { jobs.remove(&id); }
    done
}

fn u32_at(file: &mut impl Read) -> Result<u32> {
    let mut bytes = [0u8; 4];
    file.read_exact(&mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}

fn u64_at(file: &mut impl Read) -> Result<u64> {
    let mut bytes = [0u8; 8];
    file.read_exact(&mut bytes)?;
    Ok(u64::from_le_bytes(bytes))
}

#[derive(GodotClass)]
#[class(base=RefCounted, init)]
struct WorldPack {
    base: Base<RefCounted>,
}

#[godot_api]
impl WorldPack {
    /// `{"paths", "md5", "fingerprint", "stamp"}` for the pack at `path` (a
    /// filesystem path), or `{"error"}`, hashing on this thread: for tools
    /// and tests. `md5` is each file's MD5 as the pack records it, in hex;
    /// `fingerprint` hashes the whole file.
    #[func]
    fn contents(path: GString) -> VarDictionary {
        let mut result = VarDictionary::new();
        let path = std::path::PathBuf::from(path.to_string());
        let read = file_stamp(&path).context("Cannot open the world pack").and_then(|stamp| {
            let file = std::io::BufReader::new(std::fs::File::open(&path).context("Cannot open the world pack")?);
            Ok((stamp, pack_contents(file)?))
        });
        match read {
            Ok((stamp, contents)) => {
                result.set("paths", &strings(&contents.paths));
                result.set("md5", &strings(&contents.md5));
                result.set("fingerprint", &GString::from(contents.fingerprint.as_str()));
                result.set("stamp", &GString::from(stamp.as_str()));
            }
            Err(error) => result.set("error", &GString::from(format!("{error:#}").as_str())),
        }
        result
    }

    /// [`snapshot`]: `{"path", "stamp", "source_stamp", "paths", "md5"}`
    /// for this process's copy of the pack at `source`, `{"needs_copy": true}`
    /// when only a full copy would do and `clone_only`, or `{"error"}`.
    #[func]
    fn snapshot(source: GString, directory: GString, clone_only: bool) -> VarDictionary {
        let mut result = VarDictionary::new();
        match snapshot(std::path::Path::new(&source.to_string()), std::path::Path::new(&directory.to_string()), clone_only) {
            Ok(Some(copy)) => snapshot_fields(&mut result, &copy),
            Ok(None) => result.set("needs_copy", true),
            Err(error) => result.set("error", &GString::from(format!("{error:#}").as_str())),
        }
        result
    }

    /// [`snapshot_start`]: a full copy on a worker, for [`snapshot_poll`](Self::snapshot_poll).
    #[func]
    fn snapshot_start(source: GString, directory: GString) -> i64 {
        snapshot_start(std::path::PathBuf::from(source.to_string()), std::path::PathBuf::from(directory.to_string()))
    }

    /// `{}` while copying, then the snapshot's fields or `{"error"}` once.
    #[func]
    fn snapshot_poll(job: i64) -> VarDictionary {
        let mut result = VarDictionary::new();
        match snapshot_poll(job) {
            None => {}
            Some(Ok(copy)) => snapshot_fields(&mut result, &copy),
            Some(Err(error)) => result.set("error", &GString::from(error.as_str())),
        }
        result
    }

    /// [`copies_folder`] under `root`, or empty on failure.
    #[func]
    fn copies_folder(root: GString) -> GString {
        copies_folder(std::path::Path::new(&root.to_string())).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default().as_str().into()
    }

    /// [`prune_copies`] under `root`.
    #[func]
    fn prune_copies(root: GString) {
        prune_copies(std::path::Path::new(&root.to_string()));
    }

    /// [`remove_copies`]: at a clean exit.
    #[func]
    fn remove_copies() {
        remove_copies();
    }

    /// [`directory_of`]: `{"paths", "md5"}` of the pack at `path`, or `{"error"}`.
    #[func]
    fn directory(path: GString) -> VarDictionary {
        let mut result = VarDictionary::new();
        match directory_of(std::path::Path::new(&path.to_string())) {
            Ok((paths, md5)) => {
                result.set("paths", &strings(&paths));
                result.set("md5", &strings(&md5));
            }
            Err(error) => result.set("error", &GString::from(format!("{error:#}").as_str())),
        }
        result
    }

    /// [`hash_start`]: a job for [`hash_poll`](Self::hash_poll).
    #[func]
    fn hash_start(path: GString) -> i64 {
        hash_start(std::path::PathBuf::from(path.to_string()))
    }

    /// `{}` while hashing, then `{"fingerprint", "stamp"}` or `{"error"}` once.
    #[func]
    fn hash_poll(job: i64) -> VarDictionary {
        let mut result = VarDictionary::new();
        match hash_poll(job) {
            None => {}
            Some(Ok((fingerprint, stamp))) => {
                result.set("fingerprint", &GString::from(fingerprint.as_str()));
                result.set("stamp", &GString::from(stamp.as_str()));
            }
            Some(Err(error)) => result.set("error", &GString::from(error.as_str())),
        }
        result
    }

    /// [`job_cancel`]: a hash or copy job that will not be polled again.
    #[func]
    fn job_cancel(job: i64) {
        job_cancel(job);
    }

    /// Jobs still held (running, or finished and not yet polled): for tests.
    #[func]
    fn job_count() -> i64 {
        (jobs().lock().unwrap().len() + snapshot_jobs().lock().unwrap().len()) as i64
    }

    /// [`file_stamp`] of the file at `path`; empty when unavailable.
    #[func]
    fn stamp(path: GString) -> GString {
        file_stamp(std::path::Path::new(&path.to_string())).unwrap_or_default().as_str().into()
    }
}

fn snapshot_fields(result: &mut VarDictionary, copy: &Snapshot) {
    result.set("path", &GString::from(copy.path.to_string_lossy().as_ref()));
    result.set("stamp", &GString::from(copy.stamp.as_str()));
    result.set("source_stamp", &GString::from(copy.source_stamp.as_str()));
    result.set("paths", &strings(&copy.paths));
    result.set("md5", &strings(&copy.md5));
}

fn strings(values: &[String]) -> PackedStringArray {
    values.iter().map(GString::from).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn pack(format: u32, flags: u32, names: &[&str]) -> Vec<u8> {
        let mut bytes = MAGIC.to_vec();
        for value in [format, 4, 7, 2, flags] { bytes.extend(value.to_le_bytes()); }
        bytes.extend(0u64.to_le_bytes());
        let header = bytes.len() + if format >= 3 { 8 } else { 0 } + 16 * 4;
        if format >= 3 { bytes.extend((header as u64).to_le_bytes()); }
        bytes.extend([0u8; 64]);
        bytes.extend((names.len() as u32).to_le_bytes());
        for name in names {
            let mut padded = name.as_bytes().to_vec();
            while padded.len() % 4 != 0 { padded.push(0); }
            bytes.extend((padded.len() as u32).to_le_bytes());
            bytes.extend(padded);
            bytes.extend([0u8; 8 + 8 + 16 + 4]);
        }
        bytes
    }

    #[test]
    fn lists_paths_of_every_supported_format() {
        for format in [2, 3, 4] {
            let names = pack(format, 2, &["worlds/bistro/world.tscn", "res://.godot/imported/a.ctex"]);
            assert_eq!(pack_paths(Cursor::new(names)).unwrap(),
                ["res://worlds/bistro/world.tscn", "res://.godot/imported/a.ctex"], "format {format}");
        }
    }

    #[test]
    fn the_fingerprint_follows_every_byte() {
        let fingerprint = |bytes: &[u8]| pack_contents(Cursor::new(bytes.to_vec())).unwrap().fingerprint;
        let mut a = pack(4, 2, &["worlds/a/x"]);
        a.extend(b"payload bytes");
        assert_eq!(fingerprint(&a), fingerprint(&a.clone()));
        // A changed payload with the directory intact (t24).
        let mut payload = a.clone();
        *payload.last_mut().unwrap() ^= 1;
        assert_eq!(pack_paths(Cursor::new(payload.clone())).unwrap(), pack_paths(Cursor::new(a.clone())).unwrap());
        assert_ne!(fingerprint(&a), fingerprint(&payload));
        // The same directory at another file base, as a repack at another
        // alignment writes it (t22).
        let mut realigned = a.clone();
        realigned[24..32].copy_from_slice(&32u64.to_le_bytes());
        assert_eq!(realigned.len(), a.len());
        assert_ne!(fingerprint(&a), fingerprint(&realigned));
        // A changed recorded MD5.
        let mut md5 = a.clone();
        md5[a.len() - 13 - 4 - 16] ^= 1;
        assert_ne!(fingerprint(&a), fingerprint(&md5));
    }

    #[test]
    fn the_stamp_changes_when_the_file_is_rewritten_with_the_same_length_and_time() {
        let dir = std::env::temp_dir().join(format!("gft-world-pack-stamp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("w.pck");
        std::fs::write(&path, b"one").unwrap();
        let first = file_stamp(&path).unwrap();
        let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&path, b"two").unwrap();
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(modified).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), modified);
        if cfg!(unix) { assert_ne!(first, file_stamp(&path).unwrap(), "The status-change time still moves"); }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn refuses_what_cannot_be_checked() {
        assert!(pack_paths(Cursor::new(b"PK\x03\x04".to_vec())).is_err());
        assert!(pack_paths(Cursor::new(pack(4, DIRECTORY_ENCRYPTED, &["worlds/a/x"]))).is_err());
        assert!(pack_paths(Cursor::new(pack(4, 0, &["worlds/a/../../scenes/x.gd"]))).is_err());
    }

    #[test]
    fn a_snapshot_survives_a_reinstall_and_hashes_off_thread() {
        let dir = std::env::temp_dir().join(format!("gft-world-pack-snapshot-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let source = dir.join("w.pck");
        let mut bytes = pack(4, 2, &["worlds/w/x"]);
        bytes.extend(b"first");
        std::fs::write(&source, &bytes).unwrap();
        let copy = snapshot(&source, &dir.join("copies"), false).unwrap().unwrap();
        assert_eq!(copy.paths, ["res://worlds/w/x"]);
        assert_eq!(file_stamp(&source).unwrap(), copy.source_stamp, "Snapshotting leaves the source's stamp as it was (t23)");
        // An in-place write to the source never reaches the copy.
        {
            use std::io::Write;
            let mut file = std::fs::OpenOptions::new().write(true).open(&source).unwrap();
            file.seek(SeekFrom::End(-1)).unwrap();
            file.write_all(b"!").unwrap();
        }
        assert_eq!(std::fs::read(&copy.path).unwrap(), bytes, "The copy is independent of the source");
        // An atomic reinstall: a new file renamed over the source.
        let mut next = pack(4, 2, &["worlds/w/y"]);
        next.extend(b"second");
        std::fs::write(dir.join("new.pck"), &next).unwrap();
        std::fs::rename(dir.join("new.pck"), &source).unwrap();
        assert_eq!(std::fs::read(&copy.path).unwrap(), bytes, "The copy keeps the bytes that were checked");
        assert_eq!(file_stamp(&copy.path).unwrap(), copy.stamp);
        assert_ne!(file_stamp(&source).unwrap(), copy.source_stamp);
        let job = hash_start(copy.path.clone());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let hashed = loop {
            if let Some(done) = hash_poll(job) { break done.unwrap(); }
            assert!(std::time::Instant::now() < deadline, "The hash finishes");
            std::thread::yield_now();
        };
        assert_eq!(hashed.0, pack_contents(Cursor::new(bytes)).unwrap().fingerprint);
        assert!(hash_poll(job).unwrap().is_err(), "A finished job reports once");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_full_copy_runs_on_a_worker_and_folders_of_ended_runs_go() {
        let dir = std::env::temp_dir().join(format!("gft-world-pack-copies-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let source = dir.join("w.pck");
        std::fs::write(&source, pack(4, 2, &["worlds/w/x"])).unwrap();
        let job = snapshot_start(source.clone(), dir.join("copies"));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let copy = loop {
            if let Some(done) = snapshot_poll(job) { break done.unwrap(); }
            assert!(std::time::Instant::now() < deadline, "The copy finishes");
            std::thread::yield_now();
        };
        assert_eq!(copy.paths, ["res://worlds/w/x"]);
        assert_eq!(file_stamp(&source).unwrap(), copy.source_stamp);
        // An ended run: its folder's lock is free.
        let root = dir.join("root");
        std::fs::create_dir_all(root.join("ended")).unwrap();
        std::fs::write(root.join("ended/.lock"), b"").unwrap();
        // A running one: another handle holds its lock.
        std::fs::create_dir_all(root.join("running")).unwrap();
        let held = std::fs::File::create(root.join("running/.lock")).unwrap();
        held.lock().unwrap();
        prune_copies(&root);
        assert!(!root.join("ended").exists(), "An ended run's copies go");
        assert!(root.join("running").exists(), "A running launch keeps its copies");
        let own = copies_folder(&root).unwrap();
        assert!(own.starts_with(&root) && own.join(".lock").exists());
        drop(held);
        remove_copies();
        assert!(!own.exists(), "A clean exit removes this launch's copies");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
