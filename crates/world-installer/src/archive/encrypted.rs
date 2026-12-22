//! Open encrypted entries through zip-rs, after the normal directory checks.
use super::*;
use zeroize::Zeroizing;

pub(super) struct Reader {
    archive: zip::ZipArchive<File>,
    password: Zeroizing<Vec<u8>>,
    verified: bool,
}

fn zip_error(error: zip::result::ZipError) -> io::Error {
    match error {
        zip::result::ZipError::InvalidPassword => crate::password_error(),
        zip::result::ZipError::Io(error) => error,
        _ => invalid("unsupported or damaged encrypted ZIP"),
    }
}

impl Reader {
    pub fn new(file: &File, password: &[u8], count: usize, first: usize) -> io::Result<Self> {
        let mut archive = zip::ZipArchive::new(file.try_clone()?)
            .map_err(|_| invalid("invalid encrypted ZIP"))?;
        if archive.len() != count {
            return Err(invalid("inconsistent ZIP directory"));
        }
        // Check the first encrypted header before reserving the world, even
        // when world.json itself is unencrypted. Full reads still check integrity.
        archive
            .by_index_decrypt(first, password)
            .map_err(zip_error)?;
        Ok(Self {
            verified: false,
            archive,
            password: Zeroizing::new(password.to_vec()),
        })
    }

    pub fn copy(
        &mut self,
        index: usize,
        member: &Member,
        out: &mut dyn Write,
        cancel: &AtomicBool,
        progress: &dyn Fn(u64),
    ) -> io::Result<()> {
        let mut entry = self
            .archive
            .by_index_decrypt(index, &self.password)
            .map_err(zip_error)?;
        if entry.name_raw() != member.name.as_bytes()
            || entry.size() != member.size
            || entry.compressed_size() != member.packed
            || entry.header_start() != member.offset
            || !entry.encrypted()
        {
            return Err(invalid("inconsistent encrypted ZIP entry"));
        }
        let mut buf = vec![0; 256 << 10];
        let mut done = 0u64;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(crate::cancelled());
            }
            let n = match entry.read(&mut buf) {
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.raw_os_error().is_some() => return Err(e),
                Err(_) if self.verified => return Err(invalid("damaged encrypted ZIP")),
                Err(_) => return Err(crate::password_error()),
            };
            if n == 0 {
                break;
            }
            done += n as u64;
            if done > member.size {
                if !self.verified {
                    return Err(crate::password_error());
                }
                return Err(invalid("encrypted ZIP size mismatch"));
            }
            out.write_all(&buf[..n])?;
            progress(done);
        }
        if done != member.size {
            if !self.verified {
                return Err(crate::password_error());
            }
            return Err(invalid("short encrypted ZIP entry"));
        }
        self.verified |= done > 0;
        Ok(())
    }
}
