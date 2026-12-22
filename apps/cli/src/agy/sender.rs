//! Deliver one prompt through a hidden AGY client attached to the shared server.
//!
//! The client stays open until `Sender` drops. Errors never include arguments:
//! the prompt may be private.
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize};
use std::{
    ffi::OsString,
    io::{Error, ErrorKind, Read, Result},
    path::Path,
};

pub(super) struct Sender {
    child: Box<dyn Child + Send + Sync>,
    // Closing the master ends the terminal. Never take its writer: on Unix,
    // dropping that writer types a newline and EOF into the client.
    _master: Box<dyn MasterPty + Send>,
}

impl Sender {
    /// `program` is the absolute AGY executable. `args` holds profile flags only.
    pub(super) fn start(program: &Path, args: &[OsString], id: &str, prompt: &str) -> Result<Self> {
        if id.is_empty() || prompt.is_empty() || id.contains('\0') || prompt.contains('\0') {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "AGY needs a conversation ID and a prompt without NUL characters",
            ));
        }
        if !program.is_absolute() || !program.is_file() {
            return Err(Error::new(
                ErrorKind::NotFound,
                "AGY executable not found at an absolute path",
            ));
        }
        // Windows runs batch files through cmd.exe, which would interpret the prompt.
        #[cfg(windows)]
        if program.extension().is_some_and(|extension| {
            extension.eq_ignore_ascii_case("cmd") || extension.eq_ignore_ascii_case("bat")
        }) {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "AGY must be an executable, not a batch file",
            ));
        }

        let mut command = CommandBuilder::new(program);
        command.args(args);
        command.args([
            "--server",
            "--conversation",
            id,
            "--prompt-interactive",
            prompt,
        ]);
        // portable-pty otherwise starts in the home directory.
        command.cwd(std::env::current_dir()?);
        // On Windows, portable-pty replaces inherited values with registry values.
        #[cfg(windows)]
        for (key, value) in std::env::vars_os() {
            command.env(key, value);
        }
        // This client is not the pane that requested the message.
        for key in [
            "GRAFFITTY_PANE",
            "GRAFFITTY_TAB_ID",
            "GRAFFITTY_SURFACE_ID",
            "GRAFFITTY_SOCKET",
            "GRAFFITTY_TOKEN",
        ] {
            command.env_remove(key);
        }
        command.env("AGY_ENABLE_SHARED_SERVER", "1");
        // Dropping the client must not interrupt an update.
        command.env("AGY_CLI_DISABLE_AUTO_UPDATE", "true");
        command.env("TERM", "xterm-256color");

        let pair = portable_pty::native_pty_system()
            .openpty(PtySize::default())
            .map_err(|_| Error::other("Could not open a terminal for AGY"))?;
        let mut reader = pair
            .master
            .try_clone_reader()
            .map_err(|_| Error::other("Could not read the AGY terminal"))?;
        // Start draining first, so no failure after the spawn can orphan the child.
        // The thread ends when the terminal closes.
        std::thread::Builder::new()
            .name("agy-sender-drain".into())
            .spawn(move || {
                let mut buffer = [0; 16384];
                loop {
                    match reader.read(&mut buffer) {
                        Ok(0) => break,
                        Ok(_) => {}
                        Err(error) if error.kind() == ErrorKind::Interrupted => {}
                        Err(_) => break,
                    }
                }
            })?;
        // The original error can contain the full command line on Windows.
        let child = pair.slave.spawn_command(command).map_err(|error| {
            let kind = error
                .downcast_ref::<Error>()
                .map_or(ErrorKind::Other, Error::kind);
            Error::new(kind, "Could not start AGY")
        })?;
        drop(pair.slave);
        Ok(Self {
            child,
            _master: pair.master,
        })
    }

    /// An unreadable status counts as exited so callers cannot wait forever.
    pub(super) fn exited(&mut self) -> bool {
        !matches!(self.child.try_wait(), Ok(None))
    }
}

impl Drop for Sender {
    fn drop(&mut self) {
        // A reaped PID may belong to another process, so never signal it.
        // On Unix, kill sends SIGHUP, waits briefly, then sends SIGKILL.
        if !self.exited() && self.child.kill().is_ok() {
            let _ = self.child.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROMPT: &str = "private 'prompt' $HOME\nsecond line";

    #[test]
    fn start_errors_do_not_reveal_the_prompt() {
        let directory = tempfile::tempdir().unwrap();
        let missing = directory.path().join("missing");
        let invalid = directory.path().join("invalid");
        std::fs::write(&invalid, "not a program").unwrap();
        for program in [&missing, &invalid] {
            let error = Sender::start(program, &[], "id", PROMPT).err().unwrap();
            assert!(!format!("{error:?} {error}").contains("private"));
        }
        for (id, prompt) in [("", PROMPT), ("id", ""), ("i\0d", PROMPT), ("id", "a\0b")] {
            let error = Sender::start(&missing, &[], id, prompt).err().unwrap();
            assert_eq!(error.kind(), ErrorKind::InvalidInput);
        }
    }

    #[cfg(unix)]
    mod unix {
        use super::*;
        use std::time::{Duration, Instant};

        fn until(mut ready: impl FnMut() -> bool) {
            let deadline = Instant::now() + Duration::from_secs(10);
            while !ready() {
                assert!(Instant::now() < deadline, "timed out");
                std::thread::sleep(Duration::from_millis(10));
            }
        }

        // The shell receives the output path as $0 and the AGY arguments as $@.
        fn start(script: &str, output: &Path) -> Sender {
            let args: [OsString; 3] = ["-c".into(), script.into(), output.into()];
            Sender::start(Path::new("/bin/sh"), &args, "conversation", PROMPT).unwrap()
        }

        fn alive(pid: &str) -> bool {
            unsafe { libc::kill(pid.trim().parse().unwrap(), 0) == 0 }
        }

        #[test]
        fn passes_exact_arguments_and_reaps_the_client_on_drop() {
            let directory = tempfile::tempdir().unwrap();
            let output = directory.path().join("output");
            let mut sender = start(
                r#"[ -t 0 ] && [ -t 1 ] || exit 1
                printf '%s\n' "$$" "$PWD" "$AGY_ENABLE_SHARED_SERVER" "${GRAFFITTY_PANE-unset}" "$@" >"$0.tmp"
                mv "$0.tmp" "$0"
                exec sleep 60"#,
                &output,
            );
            until(|| output.exists());
            let text = std::fs::read_to_string(&output).unwrap();
            let (pid, rest) = text.split_once('\n').unwrap();
            let (directory, rest) = rest.split_once('\n').unwrap();
            assert_eq!(
                std::fs::canonicalize(directory).unwrap(),
                std::fs::canonicalize(std::env::current_dir().unwrap()).unwrap()
            );
            assert_eq!(
                rest,
                format!(
                    "1\nunset\n--server\n--conversation\nconversation\n--prompt-interactive\n{PROMPT}\n"
                )
            );
            assert!(!sender.exited());
            assert!(alive(pid));
            drop(sender);
            assert!(!alive(pid));
        }

        #[test]
        fn drop_stops_a_client_that_ignores_hangup() {
            let directory = tempfile::tempdir().unwrap();
            let output = directory.path().join("output");
            let sender = start(
                r#"trap '' HUP
                echo "$$" >"$0.tmp"
                mv "$0.tmp" "$0"
                while :; do sleep 1; done"#,
                &output,
            );
            until(|| output.exists());
            let pid = std::fs::read_to_string(&output).unwrap();
            drop(sender);
            assert!(!alive(&pid));
        }

        #[test]
        fn drains_output_until_the_client_exits() {
            let directory = tempfile::tempdir().unwrap();
            let mut sender = start("head -c 1048576 /dev/zero", directory.path());
            until(|| sender.exited());
            assert!(sender.exited());
        }
    }
}
