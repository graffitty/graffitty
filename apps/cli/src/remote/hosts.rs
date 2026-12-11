//! Remembers, per SSH destination, the platform and Graffitty executable the
//! last successful connect used. A later connect starts that executable in
//! one SSH command instead of detecting the platform and probing the install
//! again: each command pays the remote login shell's startup, which takes
//! seconds on a Windows host with a PowerShell profile.
//!
//! The memory is a hint. When the remembered start fails, the caller forgets
//! the host and detects everything again.
use super::{Error, deploy::Platform};
use serde_json::{Map, Value, json};
use std::{fs, io::Write, path::PathBuf};

const FILE: &str = "remote-hosts.json";

fn path() -> Option<PathBuf> {
    Some(graffitty_protocol::server_state_directory()?.join(FILE))
}

fn load(path: &PathBuf) -> Map<String, Value> {
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default()
}

fn store(path: &PathBuf, hosts: &Map<String, Value>) -> Result<(), Error> {
    let directory = path.parent().ok_or("Remote host memory has no directory")?;
    fs::create_dir_all(directory)?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    file.write_all(serde_json::to_string_pretty(hosts)?.as_bytes())?;
    file.persist(path)?;
    Ok(())
}

/// The platform and executable remembered for `host`, if any.
pub(super) fn recall_in(path: &PathBuf, host: &str) -> Option<(Platform, String)> {
    let entry = load(path).remove(host)?;
    let platform = Platform::known(entry["os"].as_str()?, entry["arch"].as_str()?)?;
    let executable = entry["path"].as_str().filter(|path| !path.is_empty())?;
    Some((platform, executable.to_owned()))
}

pub(super) fn remember_in(path: &PathBuf, host: &str, platform: &Platform, executable: &str) -> Result<(), Error> {
    let mut hosts = load(path);
    let entry = json!({"os": platform.os(), "arch": platform.arch(), "path": executable});
    if hosts.get(host) == Some(&entry) {
        return Ok(());
    }
    hosts.insert(host.to_owned(), entry);
    store(path, &hosts)
}

pub(super) fn forget_in(path: &PathBuf, host: &str) -> Result<(), Error> {
    let mut hosts = load(path);
    if hosts.remove(host).is_some() {
        store(path, &hosts)?;
    }
    Ok(())
}

pub(super) fn recall(host: &str) -> Option<(Platform, String)> {
    recall_in(&path()?, host)
}

/// Memory only saves time, so failing to write it does not fail a connect.
pub(super) fn remember(host: &str, platform: &Platform, executable: &str) {
    if let Some(path) = path()
        && let Err(error) = remember_in(&path, host, platform, executable)
    {
        eprintln!("Could not remember {host}: {error}");
    }
}

pub(super) fn forget(host: &str) {
    if let Some(path) = path()
        && let Err(error) = forget_in(&path, host)
    {
        eprintln!("Could not forget {host}: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_recalls_and_forgets_one_host() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("state").join(FILE);
        assert!(recall_in(&path, "work").is_none());
        let windows = Platform::known("windows", "x86_64").unwrap();
        remember_in(&path, "work", &windows, r"C:\Programs\Graffitty\tools\gft.exe").unwrap();
        let linux = Platform::known("linux", "aarch64").unwrap();
        remember_in(&path, "user@box", &linux, "/home/user/.local/bin/gft").unwrap();

        let (platform, executable) = recall_in(&path, "work").unwrap();
        assert_eq!((platform.os(), platform.arch()), ("windows", "x86_64"));
        assert_eq!(executable, r"C:\Programs\Graffitty\tools\gft.exe");

        forget_in(&path, "work").unwrap();
        assert!(recall_in(&path, "work").is_none());
        assert_eq!(recall_in(&path, "user@box").unwrap().1, "/home/user/.local/bin/gft");
    }

    #[test]
    fn ignores_entries_it_cannot_use() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(FILE);
        fs::write(&path, r#"{"a":{"os":"plan9","arch":"x86_64","path":"/gft"},"b":{"os":"linux","arch":"x86_64","path":""},"c":7}"#).unwrap();
        for host in ["a", "b", "c", "d"] {
            assert!(recall_in(&path, host).is_none(), "{host}");
        }
        fs::write(&path, "not json").unwrap();
        assert!(recall_in(&path, "a").is_none());
        let linux = Platform::known("linux", "x86_64").unwrap();
        remember_in(&path, "a", &linux, "/gft").unwrap();
        assert_eq!(recall_in(&path, "a").unwrap().1, "/gft");
    }
}
