//! One log file per day. `server.log` holds today's lines; an earlier day
//! moves to `server-YYYY-MM-DD.log`, and days older than [`KEEP_DAYS`] are
//! deleted.
//!
//! Nothing here may log: [`roll`] runs inside the server's `eprintln!`.
use chrono::{DateTime, Local, NaiveDate};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicI32, Ordering};

/// Days of earlier logs kept beside `server.log`.
pub const KEEP_DAYS: i64 = 14;

/// The adopted log's day as days from CE; 0 until [`adopt`] succeeds.
static DAY: AtomicI32 = AtomicI32::new(0);
static PATH: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Sends this process's stdout and stderr to `path`, archiving an earlier
/// day's file first. Call once, after taking the server lock: a second server
/// for the same connection file must not move the running one's log.
pub fn adopt(path: PathBuf) -> io::Result<()> {
    use std::io::IsTerminal;
    // Run by hand in a terminal: keep the output where the person sees it.
    if io::stderr().is_terminal() {
        return Ok(());
    }
    let today = Local::now().date_naive();
    if let Some(day) = last_written(&path).filter(|day| *day < today) {
        archive(&path, day)?;
    }
    redirect(&path)?;
    prune(&path, today);
    *PATH.lock().unwrap_or_else(|e| e.into_inner()) = Some(path);
    DAY.store(day_number(today), Ordering::Release);
    Ok(())
}

/// Before each log line: the first line of a new day starts a new file.
pub fn roll(today: NaiveDate) {
    let current = DAY.load(Ordering::Acquire);
    if current == 0 || current == day_number(today) {
        return;
    }
    let guard = PATH.lock().unwrap_or_else(|e| e.into_inner());
    let Some(path) = guard.as_ref() else { return };
    // Another thread rolled while this one waited.
    let current = DAY.load(Ordering::Acquire);
    if current == day_number(today) {
        return;
    }
    // Set first: a failed move keeps writing to the same file instead of
    // retrying on every line.
    DAY.store(day_number(today), Ordering::Release);
    let Some(day) = NaiveDate::from_num_days_from_ce_opt(current) else { return };
    if archive(path, day).is_ok() {
        let _ = redirect(path);
    }
    prune(path, today);
}

fn day_number(day: NaiveDate) -> i32 {
    use chrono::Datelike;
    day.num_days_from_ce()
}

/// The local day a non-empty log was last written.
fn last_written(path: &Path) -> Option<NaiveDate> {
    let metadata = fs::metadata(path).ok()?;
    if metadata.len() == 0 {
        return None;
    }
    Some(DateTime::<Local>::from(metadata.modified().ok()?).date_naive())
}

/// `server.log` for 2026-12-08 is `server-2026-12-08.log`.
fn dated(path: &Path, day: NaiveDate) -> PathBuf {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let name = match path.extension() {
        Some(extension) => format!("{stem}-{day}.{}", extension.to_string_lossy()),
        None => format!("{stem}-{day}"),
    };
    path.with_file_name(name)
}

/// Moves `path` to its dated name. An existing file for that day gains these
/// lines at its end, so each day stays one file.
fn archive(path: &Path, day: NaiveDate) -> io::Result<()> {
    let target = dated(path, day);
    if !target.exists() {
        return fs::rename(path, &target);
    }
    let mut output = options().open(&target)?;
    io::copy(&mut fs::File::open(path)?, &mut output)?;
    fs::remove_file(path)
}

/// Deletes dated logs more than [`KEEP_DAYS`] before `today`.
fn prune(path: &Path, today: NaiveDate) {
    let (Some(directory), Some(stem)) = (path.parent(), path.file_stem()) else { return };
    let Ok(entries) = fs::read_dir(directory) else { return };
    let prefix = format!("{}-", stem.to_string_lossy());
    let suffix = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(day) = name
            .to_str()
            .and_then(|n| n.strip_prefix(&prefix))
            .and_then(|n| n.strip_suffix(&suffix))
            .and_then(|n| NaiveDate::parse_from_str(n, "%Y-%m-%d").ok())
        else {
            continue;
        };
        if (today - day).num_days() > KEEP_DAYS {
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn options() -> fs::OpenOptions {
    let mut options = fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
}

/// Points stdout and stderr at `path`. Children started earlier keep the
/// file they inherited.
fn redirect(path: &Path) -> io::Result<()> {
    let file = options().open(path)?;
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        for target in [libc::STDOUT_FILENO, libc::STDERR_FILENO] {
            if unsafe { libc::dup2(file.as_raw_fd(), target) } < 0 {
                return Err(io::Error::last_os_error());
            }
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::IntoRawHandle;
        use windows_sys::Win32::System::Console::{STD_ERROR_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle};
        // Rust's stdio looks the handle up on every write. The handle stays
        // open for the process's lifetime, like an inherited one.
        let handle = file.into_raw_handle();
        for target in [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            if unsafe { SetStdHandle(target, handle as _) } == 0 {
                return Err(io::Error::last_os_error());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(text: &str) -> NaiveDate {
        NaiveDate::parse_from_str(text, "%Y-%m-%d").unwrap()
    }

    #[test]
    fn an_earlier_day_moves_to_its_dated_name() {
        let directory = tempfile::tempdir().unwrap();
        let log = directory.path().join("server.log");
        fs::write(&log, "monday\n").unwrap();
        archive(&log, day("2026-12-08")).unwrap();
        assert!(!log.exists());
        assert_eq!(fs::read_to_string(directory.path().join("server-2026-12-08.log")).unwrap(), "monday\n");
    }

    #[test]
    fn a_day_already_archived_gains_the_later_lines() {
        let directory = tempfile::tempdir().unwrap();
        let log = directory.path().join("server.log");
        fs::write(directory.path().join("server-2026-12-08.log"), "first\n").unwrap();
        fs::write(&log, "second\n").unwrap();
        archive(&log, day("2026-12-08")).unwrap();
        assert!(!log.exists());
        assert_eq!(fs::read_to_string(directory.path().join("server-2026-12-08.log")).unwrap(), "first\nsecond\n");
    }

    #[test]
    fn prune_deletes_only_dated_logs_past_the_window() {
        let directory = tempfile::tempdir().unwrap();
        let log = directory.path().join("server.log");
        let names = [
            "server.log",
            "server-2026-11-24.log", // 15 days old
            "server-2026-11-25.log", // 14 days old
            "server-2026-12-08.log",
            "server.holder.1a2b3c4d.log",
            "server-notes.log",
        ];
        for name in names {
            fs::write(directory.path().join(name), "").unwrap();
        }
        prune(&log, day("2026-12-09"));
        let mut left: Vec<_> = fs::read_dir(directory.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(left, [
            "server-2026-11-25.log",
            "server-2026-12-08.log",
            "server-notes.log",
            "server.holder.1a2b3c4d.log",
            "server.log",
        ]);
    }

    #[test]
    fn an_empty_log_has_no_day_to_archive() {
        let directory = tempfile::tempdir().unwrap();
        let log = directory.path().join("server.log");
        fs::write(&log, "").unwrap();
        assert_eq!(last_written(&log), None);
        fs::write(&log, "line\n").unwrap();
        assert_eq!(last_written(&log), Some(Local::now().date_naive()));
    }
}
