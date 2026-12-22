//! Free space where worlds are stored.
use std::path::Path;

/// Bytes an unprivileged app may still write on `path`'s volume, if known.
#[cfg(unix)]
pub(crate) fn available(path: &Path) -> Option<u64> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let path = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stats = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `path` is NUL-terminated and `stats` is written by statvfs.
    if unsafe { libc::statvfs(path.as_ptr(), stats.as_mut_ptr()) } != 0 {
        return None;
    }
    // SAFETY: statvfs returned 0, so it filled `stats`.
    let stats = unsafe { stats.assume_init() };
    #[allow(clippy::unnecessary_cast, clippy::useless_conversion)]
    Some(u64::from(stats.f_bavail).saturating_mul(stats.f_frsize as u64))
}

/// Other platforms install without the check.
#[cfg(not(unix))]
pub(crate) fn available(_path: &Path) -> Option<u64> {
    None
}
