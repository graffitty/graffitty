//! One checked wrapper, regular files only, bounded extraction into fresh staging.
mod encrypted;
mod tarball;
use flate2::Crc;
use flate2::read::DeflateDecoder;
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

const END: u32 = 0x0605_4b50;
const CENTRAL: u32 = 0x0201_4b50;
const LOCAL: u32 = 0x0403_4b50;
const END_LEN: usize = 22;
/// The end record plus the longest comment.
const END_SEARCH: u64 = END_LEN as u64 + 0xffff;
const MAX_ENTRIES: usize = 10_000;
const MAX_NAME: usize = 1024;
/// The most central directory read into memory: every entry with a
/// maximal name and room for extra fields.
pub(crate) const MAX_DIRECTORY: u64 = 16 << 20;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

#[derive(Debug)]
struct Member {
    encrypted: bool,
    name: String,
    folder: bool,
    method: u16,
    crc: u32,
    packed: u64,
    size: u64,
    offset: u64,
}

/// A zip whose directory has been read and checked.
pub(crate) enum Archive {
    Zip(Box<Zip>),
    Tar(tarball::Tarball),
}

pub(crate) struct Zip {
    encrypted: Option<encrypted::Reader>,
    file: File,
    members: Vec<Member>,
    directory_start: u64,
    root: String,
}

impl Archive {
    /// Every entry must be under one `root/`, and the unpacked files may
    /// total at most `max_bytes`. Without `root`, the first entry names it,
    /// and it must be a [`safe_root`].
    pub(crate) fn open(
        path: &Path,
        root: Option<&str>,
        max_bytes: u64,
        cancel: &AtomicBool,
        progress: &dyn Fn(u64),
    ) -> io::Result<Self> {
        Self::open_with(path, root, max_bytes, None, cancel, progress)
    }

    pub(crate) fn open_with(
        path: &Path,
        root: Option<&str>,
        max_bytes: u64,
        password: Option<&[u8]>,
        cancel: &AtomicBool,
        progress: &dyn Fn(u64),
    ) -> io::Result<Self> {
        if cancel.load(Ordering::Relaxed) {
            return Err(crate::cancelled());
        }
        let mut file = File::open(path)?;
        let length = file.metadata()?.len();
        let mut magic = [0; 4];
        if length >= 4 {
            file.read_exact(&mut magic)?;
            if magic == [0x28, 0xb5, 0x2f, 0xfd] {
                progress(0);
                let tar = tarball::scan(file, root, max_bytes, None, cancel, progress)?;
                progress(length);
                return Ok(Self::Tar(tar));
            }
        }
        let (members, directory_start, root) = read_directory(&mut file, length, root, max_bytes)?;
        if cancel.load(Ordering::Relaxed) {
            return Err(crate::cancelled());
        }
        let encrypted = if let Some(first) = members.iter().position(|m| m.encrypted && !m.folder) {
            for member in members.iter().filter(|member| member.encrypted) {
                if cancel.load(Ordering::Relaxed) {
                    return Err(crate::cancelled());
                }
                member_data(&mut file, member, directory_start)?;
            }
            let password = password.ok_or_else(crate::password_error)?;
            Some(encrypted::Reader::new(&file, password, members.len(), first)?)
        } else { None };
        Ok(Self::Zip(Box::new(Zip { file, members, directory_start, root, encrypted })))
    }

    pub(crate) fn root(&self) -> &str {
        match self { Self::Zip(zip) => &zip.root, Self::Tar(tar) => &tar.root }
    }

    pub(crate) fn unpacked_bytes(&self) -> u64 {
        match self { Self::Zip(zip) => zip.members.iter().map(|m| m.size).sum(), Self::Tar(tar) => tar.size }
    }

    pub(crate) fn manifest_bytes(&mut self, max_bytes: u64) -> io::Result<Vec<u8>> {
        match self {
            Self::Zip(zip) => zip.manifest_bytes(max_bytes),
            Self::Tar(tar) if tar.manifest.len() as u64 <= max_bytes => Ok(tar.manifest.clone()),
            _ => Err(invalid("world.json too large")),
        }
    }

    pub(crate) fn extract(self, dest: &Path, cancel: &AtomicBool, progress: &dyn Fn(u64)) -> io::Result<()> {
        match self {
            Self::Zip(zip) => zip.extract(dest, cancel, progress),
            Self::Tar(tar) => {
                let extracted = tarball::scan(tar.file, Some(&tar.root), tar.size, Some(dest), cancel, progress)?;
                if extracted.manifest != tar.manifest || extracted.size != tar.size {
                    return Err(invalid("tar changed during import"));
                }
                Ok(())
            }
        }
    }
}

impl Zip {
    /// The bytes of `root/world.json`, at most `max_bytes`, checked against
    /// their recorded size and CRC. Nothing is written to disk.
    pub(crate) fn manifest_bytes(&mut self, max_bytes: u64) -> io::Result<Vec<u8>> {
        let name = format!("{}/world.json", self.root);
        let (index, member) = self.members.iter().enumerate().find(|(_, member)| !member.folder && member.name == name)
            .ok_or_else(|| invalid(format!("incompatible world: missing {name}")))?;
        if member.size > max_bytes {
            return Err(invalid(format!("{name} is larger than {max_bytes} bytes")));
        }
        let mut bytes = Vec::with_capacity(member.size as usize);
        if member.encrypted {
            self.encrypted.as_mut().unwrap().copy(index, member, &mut bytes, &AtomicBool::new(false), &|_| {})?;
        } else {
            copy_member(&mut self.file, member, self.directory_start, &mut bytes, &AtomicBool::new(false), &|_| {})?;
        }
        Ok(bytes)
    }

    /// Unpacks into the empty folder `dest`, reporting the bytes written so far.
    pub(crate) fn extract(mut self, dest: &Path, cancel: &AtomicBool, progress: &dyn Fn(u64)) -> io::Result<()> {
        let mut done = 0;
        for (index, member) in self.members.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
            }
            let path = dest.join(&member.name);
            if member.folder {
                fs::create_dir_all(&path)?;
            } else {
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent)?;
                }
                let report = |written| progress(done + written);
                if member.encrypted {
                    let mut out = File::create_new(&path)?;
                    self.encrypted.as_mut().unwrap().copy(index, member, &mut out, cancel, &report)?;
                    out.sync_all()?;
                } else {
                    unpack(&mut self.file, member, self.directory_start, &path, cancel, &report)?;
                }
                done += member.size;
            }
        }
        Ok(())
    }
}

/// The longest wrapper folder name, in bytes: the usual file name limit.
const MAX_ROOT: usize = 255;

/// A wrapper folder found in an archive. Any letters, including Unicode,
/// uppercase, spaces and inner dots, are fine. It is never `.`, `..`, hidden,
/// a path, or a name some file system refuses or rewrites (Windows device
/// names, reserved characters, a trailing dot or space).
pub(crate) fn safe_root(root: &str) -> bool {
    const RESERVED: [char; 9] = ['/', '\\', ':', '*', '?', '"', '<', '>', '|'];
    const DEVICES: [&str; 4] = ["con", "prn", "aux", "nul"];
    let device = |stem: &str| {
        let stem = stem.to_ascii_lowercase();
        DEVICES.contains(&stem.as_str())
            || (stem.len() == 4
                && (stem.starts_with("com") || stem.starts_with("lpt"))
                && stem.as_bytes()[3].is_ascii_digit())
    };
    !root.is_empty()
        && root.len() <= MAX_ROOT
        && !root.starts_with(['.', ' '])
        && !root.ends_with(['.', ' '])
        && !root.chars().any(|c| c.is_control() || RESERVED.contains(&c))
        && !device(root.split('.').next().unwrap_or_default().trim_end())
}

/// The central directory's entries, checked, and where it starts.

fn read_directory(file: &mut File, length: u64, root: Option<&str>, max_bytes: u64) -> io::Result<(Vec<Member>, u64, String)> {
    let mut root = root.map(str::to_owned);
    // Shorter than an end record: nothing to search, and no index is safe.
    if length < END_LEN as u64 {
        return Err(invalid("not a zip archive"));
    }
    let search = END_SEARCH.min(length);
    let mut tail = vec![0; search as usize];
    file.seek(SeekFrom::Start(length - search))?;
    file.read_exact(&mut tail)?;
    // The end record whose comment reaches exactly to the end of the file.
    let end = (0..=tail.len().saturating_sub(END_LEN))
        .rev()
        .find(|&at| u32_at(&tail, at) == END && at + END_LEN + u16_at(&tail, at + 20) as usize == tail.len())
        .ok_or_else(|| invalid("not a zip archive"))?;
    let record = &tail[end..end + END_LEN];
    let (disk, start_disk) = (u16_at(record, 4), u16_at(record, 6));
    let (here, count) = (u16_at(record, 8) as usize, u16_at(record, 10) as usize);
    let (size, start) = (u64::from(u32_at(record, 12)), u64::from(u32_at(record, 16)));
    if disk != 0 || start_disk != 0 || here != count {
        return Err(invalid("split zip archives are not supported"));
    }
    if count == 0xffff || size == 0xffff_ffff || start == 0xffff_ffff {
        return Err(invalid("zip64 archives are not supported"));
    }
    if count > MAX_ENTRIES {
        return Err(invalid("the archive has too many entries"));
    }
    if size > MAX_DIRECTORY {
        return Err(invalid("the zip directory is too large"));
    }
    let end_offset = length - search + end as u64;
    if start.checked_add(size).is_none_or(|stop| stop != end_offset) {
        return Err(invalid("the zip directory is not where the archive says"));
    }
    let mut directory = vec![0; size as usize];
    file.seek(SeekFrom::Start(start))?;
    file.read_exact(&mut directory)?;

    let mut members = Vec::with_capacity(count);
    let mut seen = HashSet::new();
    let mut total = 0u64;
    let mut at = 0;
    for _ in 0..count {
        let header = directory.get(at..at + 46).ok_or_else(|| invalid("truncated zip directory"))?;
        if u32_at(header, 0) != CENTRAL {
            return Err(invalid("corrupt zip directory"));
        }
        let host = header[5];
        let flags = u16_at(header, 8);
        let method = u16_at(header, 10);
        let crc = u32_at(header, 16);
        let packed = u64::from(u32_at(header, 20));
        let size = u64::from(u32_at(header, 24));
        let (name_len, extra_len, comment_len) = (u16_at(header, 28) as usize, u16_at(header, 30) as usize, u16_at(header, 32) as usize);
        let entry_disk = u16_at(header, 34);
        let mode = u32_at(header, 38) >> 16;
        let offset = u64::from(u32_at(header, 42));
        let name = directory.get(at + 46..at + 46 + name_len).ok_or_else(|| invalid("truncated zip directory"))?;
        at += 46 + name_len + extra_len + comment_len;
        if at > directory.len() {
            return Err(invalid("truncated zip directory"));
        }
        let name = std::str::from_utf8(name).map_err(|_| invalid("a zip entry name is not UTF-8"))?;
        let encrypted = flags & 1 != 0;
        if flags & 0x40 != 0 {
            return Err(invalid(format!("{name} is encrypted")));
        }
        if entry_disk != 0 || packed == 0xffff_ffff || size == 0xffff_ffff || offset == 0xffff_ffff {
            return Err(invalid("zip64 archives are not supported"));
        }
        let folder = name.ends_with('/');
        if root.is_none() {
            let first = name.split('/').next().unwrap_or_default();
            if !name.contains('/') || !safe_root(first) {
                return Err(invalid("the zip must hold one folder with a safe name"));
            }
            root = Some(first.to_owned());
        }
        check_name(name, root.as_deref().unwrap_or_default(), folder)?;
        // Unix hosts record the file type: only plain files and folders.
        if host == 3 {
            let kind = mode & 0o170_000;
            let expected = if folder { 0o040_000 } else { 0o100_000 };
            if kind != 0 && kind != expected {
                return Err(invalid(format!("{name} is not a plain file or folder")));
            }
        }
        if folder && (size != 0 || packed != 0) {
            return Err(invalid(format!("{name} is a folder with data")));
        }
        if !folder && method != 0 && method != 8 && !(encrypted && method == 99) {
            return Err(invalid(format!("{name} uses unsupported compression {method}")));
        }
        if !folder && !encrypted && method == 0 && packed != size {
            return Err(invalid(format!("{name} has inconsistent sizes")));
        }
        if offset.checked_add(30 + packed).is_none_or(|stop| stop > start) {
            return Err(invalid(format!("{name} lies outside the archive data")));
        }
        // Case-insensitive file systems (iOS) would merge these.
        if !seen.insert(name.trim_end_matches('/').to_lowercase()) {
            return Err(invalid(format!("{name} appears twice")));
        }
        total = total.checked_add(size).filter(|&total| total <= max_bytes).ok_or_else(|| invalid(format!("the archive unpacks to more than {max_bytes} bytes")))?;
        members.push(Member { encrypted, name: name.to_owned(), folder, method, crc, packed, size, offset });
    }
    if at != directory.len() {
        return Err(invalid("corrupt zip directory"));
    }
    let root = root.ok_or_else(|| invalid("the zip holds no world folder"))?;
    Ok((members, start, root))
}

/// Accepts `root/…` relative paths made of ordinary names only.
fn check_name(name: &str, root: &str, folder: bool) -> io::Result<()> {
    let bad = || invalid(format!("unsafe path in archive: {name:?}"));
    if name.is_empty() || name.len() > MAX_NAME || name.contains(['\\', '\0', ':']) {
        return Err(bad());
    }
    let path = if folder { &name[..name.len() - 1] } else { name };
    let mut parts = path.split('/');
    if parts.next() != Some(root) {
        return Err(invalid(format!("{name} is outside {root}/")));
    }
    let mut depth = 0;
    for part in parts {
        if part.is_empty() || part == "." || part == ".." || part.chars().any(char::is_control) {
            return Err(bad());
        }
        depth += 1;
    }
    // Only folders may be the root itself.
    if !folder && depth == 0 {
        return Err(bad());
    }
    Ok(())
}

/// Writes one member to the new file `path`, checking its size and CRC.
fn unpack(file: &mut File, member: &Member, directory_start: u64, path: &Path, cancel: &AtomicBool, progress: &dyn Fn(u64)) -> io::Result<()> {
    // create_new never follows or reuses an existing path.
    let mut out = File::create_new(path)?;
    copy_member(file, member, directory_start, &mut out, cancel, progress)?;
    out.sync_all()
}

fn member_data(file: &mut File, member: &Member, directory_start: u64) -> io::Result<u64> {
    let mut header = [0; 30];
    file.seek(SeekFrom::Start(member.offset))?;
    file.read_exact(&mut header)?;
    if u32_at(&header, 0) != LOCAL || u16_at(&header, 8) != member.method
        || (u16_at(&header, 6) & 1 != 0) != member.encrypted
    {
        return Err(invalid(format!("{} has a corrupt header", member.name)));
    }
    let (name_len, extra_len) = (u16_at(&header, 26) as u64, u16_at(&header, 28) as u64);
    let mut name = vec![0; name_len as usize];
    file.read_exact(&mut name)?;
    if name != member.name.as_bytes() {
        return Err(invalid(format!("{} has a different name in its header", member.name)));
    }
    let data = member.offset + 30 + name_len + extra_len;
    if data.checked_add(member.packed).is_none_or(|stop| stop > directory_start) {
        return Err(invalid(format!("{} lies outside the archive data", member.name)));
    }
    Ok(data)
}

/// Streams one member into `out`, checking its header, size and CRC.
fn copy_member(file: &mut File, member: &Member, directory_start: u64, out: &mut dyn Write, cancel: &AtomicBool, progress: &dyn Fn(u64)) -> io::Result<()> {
    let data = member_data(file, member, directory_start)?;
    file.seek(SeekFrom::Start(data))?;
    let packed = (&mut *file).take(member.packed);
    let mut reader: Box<dyn Read + '_> = match member.method {
        0 => Box::new(packed),
        _ => Box::new(DeflateDecoder::new(packed)),
    };
    let mut crc = Crc::new();
    let mut buffer = vec![0; 256 << 10];
    let mut written = 0u64;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        let read = match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(invalid(format!("{} is corrupt: {error}", member.name))),
        };
        written += read as u64;
        if written > member.size {
            return Err(invalid(format!("{} is larger than its recorded size", member.name)));
        }
        crc.update(&buffer[..read]);
        out.write_all(&buffer[..read])?;
        progress(written);
    }
    if written != member.size || crc.sum() != member.crc {
        return Err(invalid(format!("{} does not match its recorded size and CRC", member.name)));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Archive, safe_root};
    use flate2::Crc;
    use std::path::PathBuf;

    const MANIFEST: &[u8] = br#"{"id":"harbor","name":"Harbor","version":"1.0.0","engines":{"graffitty":"*"}}"#;

    type Entry<'a> = (&'a str, &'a [u8], Option<u32>);

    fn e<'a>(name: &'a str, data: &'a [u8]) -> Entry<'a> {
        (name, data, None)
    }

    /// An entry whose recorded CRC is wrong.
    fn with_crc(entry: Entry<'_>, crc: u32) -> Entry<'_> {
        (entry.0, entry.1, Some(crc))
    }

    /// A stored zip of `(name, data, crc override)` entries, Unix host.
    fn zip(entries: &[Entry<'_>]) -> Vec<u8> {
        let (mut out, mut directory) = (Vec::new(), Vec::new());
        for &(name, data, crc_override) in entries {
            let mut crc = Crc::new();
            crc.update(data);
            let crc = crc_override.unwrap_or(crc.sum());
            let mode: u32 = if name.ends_with('/') { 0o040_755 } else { 0o100_644 };
            let offset = out.len() as u32;
            let sizes = [crc, data.len() as u32, data.len() as u32];
            out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            out.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            sizes.iter().for_each(|v| out.extend_from_slice(&v.to_le_bytes()));
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&[0, 0]);
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(data);
            directory.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            directory.extend_from_slice(&[20, 3, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            sizes.iter().for_each(|v| directory.extend_from_slice(&v.to_le_bytes()));
            directory.extend_from_slice(&(name.len() as u16).to_le_bytes());
            directory.extend_from_slice(&[0; 8]);
            directory.extend_from_slice(&(mode << 16).to_le_bytes());
            directory.extend_from_slice(&offset.to_le_bytes());
            directory.extend_from_slice(name.as_bytes());
        }
        let (start, size, count) = (out.len() as u32, directory.len() as u32, entries.len() as u16);
        out.extend_from_slice(&directory);
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&start.to_le_bytes());
        out.extend_from_slice(&[0, 0]);
        out
    }

    /// Writes `bytes` to a fresh temporary file, removed on drop.
    struct Temp(PathBuf);
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    fn temp(bytes: &[u8]) -> Temp {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!("gft-archive-{}-{}.zip", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        std::fs::write(&path, bytes).unwrap();
        Temp(path)
    }

    fn open(entries: &[Entry<'_>]) -> std::io::Result<Archive> {
        let file = temp(&zip(entries));
        // The archive keeps its file open, so removing the path here is fine.
        Archive::open(&file.0, None, 1 << 20, &std::sync::atomic::AtomicBool::new(false), &|_| {})
    }

    #[test]
    fn wrapper_names_may_use_any_letters_but_never_escape_or_hide() {
        for name in ["harbor", "Harbor", "My Harbor", "harbor.v1", "Hafen Köln", "港口", "a"] {
            assert!(safe_root(name), "{name:?} is safe");
        }
        let long = "a".repeat(256);
        for name in ["", ".", "..", ".hidden", " lead", "trail ", "trail.", "a/b", "a\\b", "C:", "a*b", "a?b",
            "a\"b", "a<b", "a>b", "a|b", "tab\tname", "line\nbreak", "CON", "con.world", "Nul", "COM1", "lpt9.zip", &long]
        {
            assert!(!safe_root(name), "{name:?} is refused");
        }
        assert!(safe_root("Console") && safe_root("COM10") && safe_root("lpt"));
    }

    #[test]
    fn a_wrapper_with_spaces_case_and_unicode_opens_and_contains_its_entries() {
        let root = "My Harbor.v1 港口";
        let init = format!("{root}/init.lua");
        let json = format!("{root}/world.json");
        let archive = open(&[e(&format!("{root}/"), b""), e(&init, b"return {}"), e(&json, MANIFEST)]).unwrap();
        assert_eq!(archive.root(), root);
        // Every later entry is still held inside that exact wrapper.
        for escape in [format!("{root}/../evil"), format!("{root}//evil"), "Other/evil".to_owned(), format!("{root}x/evil")] {
            let error = open(&[e(&init, b"x"), e(&escape, b"x")]).err().expect("refused");
            assert!(error.to_string().contains("unsafe path") || error.to_string().contains("outside"), "{escape}: {error}");
        }
        for bad in ["../init.lua", "./init.lua", ".hidden/init.lua", "CON/init.lua", "a:b/init.lua"] {
            let error = open(&[e(bad, b"x")]).err().expect("refused");
            assert!(error.to_string().contains("must hold one folder"), "{bad}: {error}");
        }
    }

    #[test]
    fn manifest_bytes_reads_the_exact_bounded_world_json() {
        let mut archive = open(&[
            e("Harbor/init.lua", b"return {}"),
            e("Harbor/sub/world.json", b"{}"),
            e("Harbor/world.json", MANIFEST),
        ])
        .unwrap();
        assert_eq!(archive.manifest_bytes(MANIFEST.len() as u64).unwrap(), MANIFEST);
        let error = archive.manifest_bytes(MANIFEST.len() as u64 - 1).unwrap_err();
        assert!(error.to_string().contains("larger than"), "{error}");
        // A refused read leaves the directory and its totals intact.
        assert_eq!(archive.unpacked_bytes(), 9 + 2 + MANIFEST.len() as u64);

        let mut nested = open(&[e("Harbor/init.lua", b"return {}"), e("Harbor/sub/world.json", MANIFEST)]).unwrap();
        assert!(nested.manifest_bytes(1 << 10).unwrap_err().to_string().contains("missing Harbor/world.json"));

        let mut corrupt = open(&[e("Harbor/init.lua", b"return {}"), with_crc(e("Harbor/world.json", MANIFEST), 1)]).unwrap();
        assert!(corrupt.manifest_bytes(1 << 10).unwrap_err().to_string().contains("CRC"));
    }
}
