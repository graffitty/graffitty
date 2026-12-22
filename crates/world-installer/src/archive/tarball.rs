//! Validate the stream before reserving the world. Repeat all checks on extraction.
use super::*;

pub(crate) struct Tarball {
    pub file: File,
    pub root: String,
    pub size: u64,
    pub manifest: Vec<u8>,
}

struct ScanReader<'a> {
    file: &'a File,
    cancel: &'a AtomicBool,
    read: u64,
    report: Option<&'a dyn Fn(u64)>,
}

impl Read for ScanReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cancel.load(Ordering::Relaxed) {
            // Non-Interrupted so BufReader/read_exact stop immediately;
            // `scan` maps errors while cancelled back to `crate::cancelled()`.
            return Err(io::Error::other("cancelled"));
        }
        let n = (&*self.file).read(buf)?;
        if n > 0 {
            self.read += n as u64;
            if let Some(report) = self.report {
                report(self.read);
            }
        }
        Ok(n)
    }
}

pub(super) fn scan(
    file: File,
    root: Option<&str>,
    limit: u64,
    dest: Option<&Path>,
    cancel: &AtomicBool,
    progress: &dyn Fn(u64),
) -> io::Result<Tarball> {
    scan_inner(file, root, limit, dest, cancel, progress).map_err(|error| {
        if cancel.load(Ordering::Relaxed) {
            crate::cancelled()
        } else {
            error
        }
    })
}

fn scan_inner(
    mut file: File,
    root: Option<&str>,
    limit: u64,
    dest: Option<&Path>,
    cancel: &AtomicBool,
    progress: &dyn Fn(u64),
) -> io::Result<Tarball> {
    if cancel.load(Ordering::Relaxed) {
        return Err(crate::cancelled());
    }
    file.rewind()?;
    let reader = ScanReader {
        file: &file,
        cancel,
        read: 0,
        report: dest.is_none().then_some(progress),
    };
    let mut decoder = zstd::Decoder::new(reader)?;
    decoder.window_log_max(27)?;
    // Bound headers, padding and trailing data independently of declared payloads.
    let mut archive = tar::Archive::new(decoder.take(limit + MAX_DIRECTORY + 1));
    let mut root = root.map(str::to_owned);
    let mut seen = HashSet::new();
    let mut manifest = None;
    let mut total = 0u64;
    let mut buf = vec![0; 256 << 10];
    let mut next_name = None;
    for (index, entry) in archive.entries()?.raw(true).enumerate() {
        if index >= MAX_ENTRIES * 2 + 1 {
            return Err(invalid("too many tar entries"));
        }
        let mut entry = entry?;
        let kind = entry.header().entry_type();
        let size = entry.size();
        let global = kind.is_pax_global_extensions();
        if global || kind.is_pax_local_extensions() || kind.is_gnu_longname() {
            if size > 65536 || next_name.is_some() {
                return Err(invalid("invalid tar path extension"));
            }
            if kind.is_gnu_longname() {
                let mut name = Vec::new();
                entry.read_to_end(&mut name)?;
                if name.last() == Some(&0) {
                    name.pop();
                }
                next_name = Some(name);
            } else if let Some(fields) = entry.pax_extensions()? {
                for field in fields {
                    let field = field?;
                    match field.key_bytes() {
                        b"path" if global => return Err(invalid("global tar path override")),
                        b"path" => next_name = Some(field.value_bytes().to_vec()),
                        b"size" | b"linkpath" => return Err(invalid("unsupported tar override")),
                        _ => {}
                    }
                }
            }
            continue;
        }
        let folder = kind.is_dir();
        if !(kind.is_file() || (folder && size == 0)) {
            return Err(invalid("tar requires plain files and folders"));
        }
        let raw = next_name
            .take()
            .unwrap_or_else(|| entry.path_bytes().into_owned());
        let mut name = String::from_utf8(raw).map_err(|_| invalid("invalid tar name"))?;
        if let Some(relative) = name.strip_prefix("./") {
            name = relative.to_owned();
        }
        if seen.len() >= MAX_ENTRIES {
            return Err(invalid("too many tar files"));
        }
        if folder && !name.ends_with('/') {
            name.push('/');
        }
        let wrapper = root.get_or_insert_with(|| name.split('/').next().unwrap_or("").to_owned());
        if !safe_root(wrapper) {
            return Err(invalid("unsafe tar wrapper"));
        }
        check_name(&name, wrapper, folder)?;
        if !seen.insert(name.trim_end_matches('/').to_lowercase()) {
            return Err(invalid("duplicate tar path"));
        }
        if folder {
            if let Some(dir) = dest {
                fs::create_dir_all(dir.join(&name))?;
            }
            continue;
        }
        let end = total
            .checked_add(size)
            .filter(|&n| n <= limit)
            .ok_or_else(|| invalid("tar exceeds extraction limit"))?;
        let meta = name == format!("{wrapper}/world.json");
        if meta && size > crate::manifest::LIMIT {
            return Err(invalid("world.json too large"));
        }
        let mut output = if let Some(dir) = dest {
            let path = dir.join(&name);
            fs::create_dir_all(path.parent().unwrap())?;
            Some(File::create_new(path)?)
        } else {
            None
        };
        let mut bytes = Vec::new();
        while total < end {
            if cancel.load(Ordering::Relaxed) {
                return Err(crate::cancelled());
            }
            let len = (end - total).min(buf.len() as u64) as usize;
            entry.read_exact(&mut buf[..len])?;
            if meta {
                bytes.extend_from_slice(&buf[..len]);
            }
            if let Some(out) = &mut output {
                out.write_all(&buf[..len])?;
            }
            total += len as u64;
            if dest.is_some() {
                progress(total);
            }
        }
        if let Some(out) = output {
            out.sync_all()?;
        }
        if meta {
            manifest = Some(bytes);
        }
    }
    let mut stream = archive.into_inner();
    // Read through the Zstandard checksum and reject non-padding after the tar.
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(crate::cancelled());
        }
        let n = stream.read(&mut buf)?;
        if n == 0 {
            break;
        }
        if buf[..n].iter().any(|b| *b != 0) {
            return Err(invalid("unexpected data after tar"));
        }
    }
    if stream.limit() == 0 || next_name.is_some() {
        return Err(invalid("invalid tar length"));
    }
    drop(stream);
    if cancel.load(Ordering::Relaxed) {
        return Err(crate::cancelled());
    }
    Ok(Tarball {
        file,
        root: root.ok_or_else(|| invalid("empty tar"))?,
        size: total,
        manifest: manifest.ok_or_else(|| invalid("missing world.json"))?,
    })
}
