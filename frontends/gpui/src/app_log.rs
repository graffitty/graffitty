//! The app's log: everything it prints to stderr is also kept in a log
//! file, which the messages panel's "Open log" shows.
//!
//! The file is `--log-file PATH`, else `graffitty-gpui.log` in Graffitty's
//! state directory. An existing file over 8 MiB moves to `PATH.1` at
//! startup and new lines are appended.
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const ROTATE_BYTES: u64 = 8 * 1024 * 1024;

static PATH: OnceLock<Option<PathBuf>> = OnceLock::new();

/// Where this run logs, once [`start`] chose it.
pub fn path() -> Option<&'static Path> {
    PATH.get().and_then(|p| p.as_deref())
}

fn chosen(args: &[String]) -> Option<PathBuf> {
    if let Some(i) = args.iter().position(|a| a == "--log-file") {
        return args.get(i + 1).map(PathBuf::from);
    }
    Some(crate::commands::state_directory()?.join("graffitty-gpui.log"))
}

/// Moves a full log aside.
fn rotate(path: &Path) {
    if std::fs::metadata(path).is_ok_and(|m| m.len() > ROTATE_BYTES) {
        let old = PathBuf::from(format!("{}.1", path.display()));
        let _ = std::fs::remove_file(&old);
        let _ = std::fs::rename(path, old);
    }
}

/// Opens the log and copies stderr into it; stderr keeps printing too.
pub fn start() {
    let args: Vec<String> = std::env::args().collect();
    let path = chosen(&args).and_then(|path| {
        std::fs::create_dir_all(path.parent()?).ok()?;
        rotate(&path);
        let file = std::fs::OpenOptions::new().create(true).append(true).open(&path).ok()?;
        tee_stderr(file).then_some(path)
    });
    let _ = PATH.set(path);
}

/// Ends the process once the worker has copied everything printed so far.
/// `process::exit` alone can end it first and lose the reason.
pub fn exit(code: i32) -> ! {
    use std::io::Write;
    if path().is_some() {
        *COPIED.0.lock().unwrap() = false;
        let mut stderr = std::io::stderr();
        if stderr.write_all(&[MARK]).and_then(|()| stderr.flush()).is_ok() {
            let copied = COPIED.0.lock().unwrap();
            let _ = COPIED.1.wait_timeout_while(copied, std::time::Duration::from_secs(2), |copied| !*copied);
        }
    }
    std::process::exit(code)
}

/// A byte no message contains: everything before it has been copied.
const MARK: u8 = 0;
static COPIED: (std::sync::Mutex<bool>, std::sync::Condvar) = (std::sync::Mutex::new(false), std::sync::Condvar::new());

/// The worker: copies stderr's pipe to the terminal and the log.
#[cfg(any(unix, windows))]
fn copy(mut reader: impl std::io::Read, mut terminal: Option<std::fs::File>, mut file: std::fs::File) {
    use std::io::Write;
    let mut buffer = [0u8; 8192];
    loop {
        let n = match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        let marked = buffer[..n].contains(&MARK);
        for part in buffer[..n].split(|&byte| byte == MARK) {
            if let Some(terminal) = terminal.as_mut() {
                let _ = terminal.write_all(part);
            }
            let _ = file.write_all(part);
        }
        if marked {
            *COPIED.0.lock().unwrap() = true;
            COPIED.1.notify_all();
        }
    }
}

#[cfg(unix)]
fn tee_stderr(file: std::fs::File) -> bool {
    use std::os::fd::{AsFd, AsRawFd};

    let Ok(original) = std::io::stderr().as_fd().try_clone_to_owned() else { return false };
    let Ok((reader, writer)) = std::io::pipe() else { return false };
    let terminal = std::fs::File::from(original);
    let worker = std::thread::Builder::new().name("app-log".into()).spawn(move || copy(reader, Some(terminal), file));
    // Redirect only after the reader exists. On failure the writer drops,
    // the reader sees EOF and the original stderr stays available.
    worker.is_ok() && unsafe { libc::dup2(writer.as_raw_fd(), libc::STDERR_FILENO) } >= 0
}

#[cfg(windows)]
fn tee_stderr(file: std::fs::File) -> bool {
    use std::ffi::c_void;
    use std::os::windows::io::{FromRawHandle, RawHandle};

    const STD_ERROR_HANDLE: u32 = (-12i32) as u32;
    const INVALID_HANDLE: *mut c_void = (-1isize) as *mut c_void;
    const DUPLICATE_SAME_ACCESS: u32 = 0x0000_0002;
    const O_WRONLY: i32 = 0x0001;
    const O_BINARY: i32 = 0x8000;
    const STDERR_FD: i32 = 2;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreatePipe(
            h_read_pipe: *mut *mut c_void,
            h_write_pipe: *mut *mut c_void,
            lp_pipe_attributes: *const c_void,
            n_size: u32,
        ) -> i32;
        fn GetStdHandle(n_std_handle: u32) -> *mut c_void;
        fn SetStdHandle(n_std_handle: u32, h_handle: *mut c_void) -> i32;
        fn GetCurrentProcess() -> *mut c_void;
        fn DuplicateHandle(
            h_source_process: *mut c_void,
            h_source_handle: *mut c_void,
            h_target_process: *mut c_void,
            lp_target_handle: *mut *mut c_void,
            dw_desired_access: u32,
            b_inherit_handle: i32,
            dw_options: u32,
        ) -> i32;
        fn CloseHandle(h_object: *mut c_void) -> i32;
    }

    unsafe extern "C" {
        fn _open_osfhandle(osfhandle: isize, flags: i32) -> i32;
        fn _dup2(fd1: i32, fd2: i32) -> i32;
        fn _close(fd: i32) -> i32;
    }

    unsafe {
        let mut read_handle: *mut c_void = std::ptr::null_mut();
        let mut write_handle: *mut c_void = std::ptr::null_mut();
        if CreatePipe(&mut read_handle, &mut write_handle, std::ptr::null(), 0) == 0 {
            return false;
        }
        let original = GetStdHandle(STD_ERROR_HANDLE);
        let has_original = !original.is_null() && original != INVALID_HANDLE;
        let proc = GetCurrentProcess();
        let mut dup_original: *mut c_void = std::ptr::null_mut();
        let terminal = if has_original
            && DuplicateHandle(
                proc,
                original,
                proc,
                &mut dup_original,
                0,
                0,
                DUPLICATE_SAME_ACCESS,
            ) != 0
        {
            Some(std::fs::File::from_raw_handle(dup_original as RawHandle))
        } else {
            None
        };

        // Save a live duplicate of `original` before `_dup2(pipe_fd, STDERR_FD)`
        // closes fd 2's underlying OS handle (which may be `original` itself),
        // so rollback can restore a guaranteed-live handle for both CRT fd 2
        // and `STD_ERROR_HANDLE`.
        let mut backup_original: *mut c_void = std::ptr::null_mut();
        if has_original
            && DuplicateHandle(
                proc,
                original,
                proc,
                &mut backup_original,
                0,
                0,
                DUPLICATE_SAME_ACCESS,
            ) == 0
        {
            backup_original = std::ptr::null_mut();
        }

        // Redirect MSVC CRT fd 2 through an independent duplicate of
        // `write_handle` (`_open_osfhandle` transfers ownership to the CRT fd
        // and closes it on `_close`), so C/C++ `fprintf(stderr, ...)` and
        // `_write(2, ...)` go into the pipe alongside Win32 stderr writes.
        let mut crt_write_handle: *mut c_void = std::ptr::null_mut();
        let mut crt_redirected = false;
        if DuplicateHandle(
            proc,
            write_handle,
            proc,
            &mut crt_write_handle,
            0,
            0,
            DUPLICATE_SAME_ACCESS,
        ) != 0
        {
            let pipe_fd = _open_osfhandle(crt_write_handle as isize, O_WRONLY | O_BINARY);
            if pipe_fd >= 0 {
                crt_redirected = _dup2(pipe_fd, STDERR_FD) == 0;
                let _ = _close(pipe_fd);
            } else {
                CloseHandle(crt_write_handle);
            }
        }

        let rollback = |crt_redirected: bool| {
            // Restore CRT fd 2 first because UCRT `_dup2` on fd 2 updates
            // `STD_ERROR_HANDLE`, then restore `STD_ERROR_HANDLE` to a
            // guaranteed-live handle.
            if crt_redirected {
                if !backup_original.is_null() {
                    let mut restore_handle: *mut c_void = std::ptr::null_mut();
                    if DuplicateHandle(
                        proc,
                        backup_original,
                        proc,
                        &mut restore_handle,
                        0,
                        0,
                        DUPLICATE_SAME_ACCESS,
                    ) != 0
                    {
                        let restore_fd =
                            _open_osfhandle(restore_handle as isize, O_WRONLY | O_BINARY);
                        if restore_fd >= 0 {
                            let _ = _dup2(restore_fd, STDERR_FD);
                            let _ = _close(restore_fd);
                        } else {
                            CloseHandle(restore_handle);
                        }
                    } else {
                        let _ = _close(STDERR_FD);
                    }
                    if SetStdHandle(STD_ERROR_HANDLE, backup_original) == 0 {
                        CloseHandle(backup_original);
                    }
                } else {
                    let _ = _close(STDERR_FD);
                    let _ = SetStdHandle(STD_ERROR_HANDLE, original);
                }
            } else {
                let _ = SetStdHandle(STD_ERROR_HANDLE, original);
                if !backup_original.is_null() {
                    CloseHandle(backup_original);
                }
            }
            CloseHandle(write_handle);
        };

        // Set `STD_ERROR_HANDLE` after `_dup2` so Rust's `std::io::stderr()`
        // and Win32 callers write to `write_handle`.
        if SetStdHandle(STD_ERROR_HANDLE, write_handle) == 0 {
            rollback(crt_redirected);
            CloseHandle(read_handle);
            return false;
        }

        let reader = std::fs::File::from_raw_handle(read_handle as RawHandle);
        let spawned = std::thread::Builder::new()
            .name("app-log".into())
            .spawn(move || copy(reader, terminal, file));
        match spawned {
            Ok(_) => {
                // `write_handle` (STD_ERROR_HANDLE) and CRT fd 2 stay open for
                // the process lifetime; close the rollback backup duplicate.
                if !backup_original.is_null() {
                    CloseHandle(backup_original);
                }
                true
            }
            Err(_) => {
                // `reader` and `terminal` were moved into the failed closure
                // and dropped, closing `read_handle` and `dup_original`.
                rollback(crt_redirected);
                false
            }
        }
    }
}

#[cfg(not(any(unix, windows)))]
fn tee_stderr(_file: std::fs::File) -> bool {
    false
}

/// The log's text for the viewer, at most its last `limit` bytes.
pub fn read(limit: usize) -> String {
    let Some(path) = path() else { return String::new() };
    let Ok(bytes) = std::fs::read(path) else { return String::new() };
    let start = bytes.len().saturating_sub(limit);
    String::from_utf8_lossy(&bytes[start..]).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_file_argument_wins() {
        let args = ["gpui".to_owned(), "--log-file".to_owned(), "/tmp/x.log".to_owned()];
        assert_eq!(chosen(&args), Some(PathBuf::from("/tmp/x.log")));
    }

    #[test]
    fn a_full_log_moves_aside() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.log");
        std::fs::write(&path, vec![b'x'; ROTATE_BYTES as usize + 1]).unwrap();
        rotate(&path);
        assert!(!path.exists());
        assert!(dir.path().join("a.log.1").exists());
        std::fs::write(&path, b"small").unwrap();
        rotate(&path);
        assert!(path.exists());
    }
}
