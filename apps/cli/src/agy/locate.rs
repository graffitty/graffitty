//! Find the conversation and profile of an AGY client started without the
//! launcher, for a checkpoint. A client holds the lock of the conversation it
//! shows. On a shared server the server holds it, and only the log tells.
use super::{observe, profile_home};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
};
use uuid::Uuid;

/// AGY names its process in the first lines of a log.
const HEADER_LINES: usize = 20;

pub(crate) struct Client {
    pub(crate) conversation: Option<String>,
    pub(crate) profile: PathBuf,
    /// Attached to the profile's shared server.
    pub(crate) shared: bool,
}

pub(crate) fn client(pid: i64) -> Client {
    let process = u32::try_from(pid).ok();
    // Windows exposes neither, so only the default profile is found there.
    let args = process
        .and_then(graffitty_platform::process_env::arguments)
        .unwrap_or_default();
    let cwd = process
        .and_then(graffitty_platform::process_cwd::for_pid)
        .unwrap_or_default();
    resolve(pid, &args, &cwd, crate::sessions::open_paths(pid))
}

fn resolve(pid: i64, args: &[String], cwd: &Path, open: Vec<PathBuf>) -> Client {
    let path = |names: &[&str]| option(args, names).map(|path| cwd.join(path));
    let declared = path(&["gemini_dir", "gemini-dir"]).filter(|path| path.is_absolute());
    let shared = option(args, &["server"]).is_some_and(|value| value != "false");
    let locks: BTreeSet<_> = open.iter().filter_map(|path| locked(path)).collect();
    if locks.len() == 1
        && let Some((profile, conversation)) = locks.into_iter().next()
    {
        return Client {
            conversation: Some(conversation),
            profile: declared.unwrap_or(profile),
            shared,
        };
    }
    // Clients started in the same second write to one default log, and read the
    // logs of others. Without a lock, a client alone shows no conversation yet.
    let mut log = path(&["log-file"]).filter(|path| path.is_file());
    if log.is_none() && (shared || open.is_empty()) {
        log = written_by(pid, open).or_else(|| {
            let profile = declared.clone().or_else(|| profile_home(None).ok())?;
            let logs = fs::read_dir(profile.join("antigravity-cli/log")).ok()?;
            written_by(pid, logs.filter_map(|entry| Some(entry.ok()?.path())))
        });
    }
    let profile = declared
        .or_else(|| log.as_deref().and_then(profile_of))
        .or_else(|| profile_home(None).ok())
        .unwrap_or_default();
    Client {
        conversation: log.and_then(|log| conversation(&log, args)),
        profile,
        shared,
    }
}

/// The profile and conversation of `<profile>/antigravity-cli/presence/<id>.lock`.
fn locked(path: &Path) -> Option<(PathBuf, String)> {
    let dir = path.parent()?;
    let id = Uuid::parse_str(path.file_stem()?.to_str()?).ok()?;
    (path.extension()? == "lock" && dir.ends_with("antigravity-cli/presence"))
        .then(|| Some((dir.ancestors().nth(2)?.to_path_buf(), id.to_string())))?
}

/// The value of a Go-style option: `-x v`, `--x v`, `-x=v` or `--x=v`. An
/// option without a value yields whatever follows it.
fn option<'a>(args: &'a [String], names: &[&str]) -> Option<&'a str> {
    let args = args.get(1..)?;
    let end = args.iter().position(|arg| arg == "--").unwrap_or(args.len());
    args[..end].iter().enumerate().rev().find_map(|(index, arg)| {
        let option = arg.strip_prefix("--").or_else(|| arg.strip_prefix('-'))?;
        let (name, value) = match option.split_once('=') {
            Some((name, value)) => (name, Some(value)),
            None => (option, None),
        };
        names
            .contains(&name)
            .then(|| value.unwrap_or_else(|| args.get(index + 1).map_or("", String::as_str)))
    })
}

/// The profile of a log at its default place, `<profile>/antigravity-cli/log/*.log`.
fn profile_of(log: &Path) -> Option<PathBuf> {
    let dir = log.parent()?;
    (log.extension()? == "log" && dir.ends_with("antigravity-cli/log"))
        .then(|| dir.ancestors().nth(2).map(Path::to_path_buf))?
}

/// The newest log this process started. A process ID can be reused, and only
/// the newest log can belong to the running one.
fn written_by(pid: i64, logs: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
    let mut logs: Vec<_> = logs
        .into_iter()
        .filter(|path| profile_of(path).is_some())
        .filter_map(|path| Some((fs::metadata(&path).ok()?.modified().ok()?, path)))
        .collect();
    logs.sort();
    let start = format!("Starting language server process with pid {pid}");
    logs.into_iter().rev().map(|(_, path)| path).find(|path| {
        lines(path).is_some_and(|mut lines| {
            lines
                .by_ref()
                .take(HEADER_LINES)
                .any(|line| line.trim_end().ends_with(&start))
        })
    })
}

fn lines(path: &Path) -> Option<impl Iterator<Item = String>> {
    Some(
        BufReader::new(File::open(path).ok()?)
            .split(b'\n')
            .map_while(Result::ok)
            .map(|line| String::from_utf8_lossy(&line).into_owned()),
    )
}

/// The conversation on screen: the one asked for, then each switch in the log.
fn conversation(log: &Path, args: &[String]) -> Option<String> {
    let mut current = option(args, &["conversation", "resume", "r"])
        .and_then(|id| Uuid::parse_str(id).ok())
        .map(|id| id.to_string());
    for line in lines(log)? {
        if line.contains("ignoring --conversation flag") {
            current = None;
        }
        observe(&line, &mut current);
    }
    current
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIRST: &str = "ec33ebf9-0cba-4100-8142-c61503f6c587";
    const SECOND: &str = "0b7f4a52-6f0e-4d0c-9b57-0d1f3f0f7c11";

    fn args(line: &str) -> Vec<String> {
        line.split(' ').map(str::to_owned).collect()
    }

    fn profile(log: &str) -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let path = root.join("antigravity-cli/log/cli-1.log");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, log).unwrap();
        (dir, root, path)
    }

    fn started(pid: i64) -> String {
        format!("I1222 10:00:00 1 server.go:42] Starting language server process with pid {pid}\n")
    }

    fn streaming(id: &str) -> String {
        format!("I1222 10:00:00 1 conversation_manager.go:1639] Streaming conversation {id}\n")
    }

    #[test]
    fn options_take_every_go_spelling() {
        for line in ["agy --r=x", "agy -r x", "agy a --r x", "agy -r y -r=x"] {
            assert_eq!(option(&args(line), &["r"]), Some("x"), "{line}");
        }
        for line in ["agy", "agy r x", "agy -- -r x", "-r x"] {
            assert_eq!(option(&args(line), &["r"]), None, "{line}");
        }
    }

    #[test]
    fn a_client_alone_holds_the_lock_of_its_conversation() {
        // Another client's stream is in the log that both opened.
        let (_dir, root, log) = profile(&(started(7) + &streaming(FIRST)));
        let lock = root.join(format!("antigravity-cli/presence/{SECOND}.lock"));
        let other = lock.with_file_name(format!("{FIRST}.lock"));
        let find = |open: &[&PathBuf]| {
            let open = open.iter().map(|path| path.to_path_buf()).collect();
            let found = resolve(7, &args("agy"), Path::new("/"), open);
            (found.conversation, found.profile)
        };
        assert_eq!(find(&[&log, &lock]), (Some(SECOND.into()), root));
        assert_eq!(find(&[&log]).0, None, "nothing asked yet");
        assert_eq!(find(&[&log, &lock, &other]).0, None);
    }

    #[test]
    fn a_shared_client_shows_the_latest_conversation_of_its_own_log() {
        let (_dir, root, log) = profile(&(started(7) + &streaming(FIRST) + &streaming(SECOND)));
        let found = resolve(7, &args("agy --server"), Path::new("/"), vec!["/dev/null".into(), log.clone()]);
        assert_eq!(found.conversation.as_deref(), Some(SECOND));
        assert_eq!(found.profile, root);
        assert!(found.shared);

        // Clients read each other's logs. The newest here belongs to another.
        let other = log.with_file_name("cli-2.log");
        fs::write(&other, started(8) + &streaming(FIRST)).unwrap();
        let open = vec![other.clone(), log];
        let found = resolve(7, &args("agy --server"), Path::new("/"), open);
        assert_eq!(found.conversation.as_deref(), Some(SECOND));
        let found = resolve(9, &args("agy --server"), Path::new("/"), vec![other]);
        assert_eq!(found.conversation, None);
    }

    #[test]
    fn a_named_log_and_profile_are_relative_to_the_client() {
        let (_dir, root, other) = profile(&(started(8) + &streaming(SECOND)));
        let log = root.join("client.txt");
        fs::write(&log, streaming(FIRST)).unwrap();
        let line = args("agy --gemini_dir=account --server --log-file client.txt");
        let found = resolve(7, &line, &root, vec![other, log]);
        assert_eq!(found.conversation.as_deref(), Some(FIRST));
        assert_eq!(found.profile, root.join("account"));
        assert!(found.shared);
    }

    #[test]
    fn a_requested_conversation_counts_until_the_log_says_otherwise() {
        let line = args(&format!("agy --server --conversation {FIRST}"));
        let ask = |log: &str| {
            let (_dir, _, path) = profile(&(started(7) + log));
            resolve(7, &line, Path::new("/"), vec![path]).conversation
        };
        assert_eq!(ask("").as_deref(), Some(FIRST));
        assert_eq!(ask(&streaming(SECOND)).as_deref(), Some(SECOND));
        let unknown = "W1222 10:00:00 1 projectresolve.go:9] Conversation ID not found, ignoring --conversation flag\n";
        assert_eq!(ask(unknown), None);
        let new = "I1222 10:00:00 1 conversation_manager.go:983] Starting new conversation (agent=x)\n";
        assert_eq!(ask(new), None);
    }

    #[test]
    fn without_open_files_the_log_must_name_the_process() {
        let (_dir, root, _) = profile(&(started(77) + &streaming(FIRST)));
        let line = args(&format!("agy --gemini_dir={}", root.display()));
        let find = |pid| resolve(pid, &line, Path::new("/"), vec![]).conversation;
        assert_eq!(find(77).as_deref(), Some(FIRST));
        assert_eq!(find(7), None);
    }
}
