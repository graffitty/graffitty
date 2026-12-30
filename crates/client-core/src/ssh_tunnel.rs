//! An SSH server's tunnel: `gft remote connect --stdio` signs in over
//! OpenSSH, forwards the server's port, and reports progress, login
//! prompts and the local endpoint as JSON lines.
//!
//! Only this pipe receives the login prompts. Closing stdin ends the CLI,
//! which closes the tunnel; server shells keep running.
use crate::localization;
use crate::transport::SavedConnection;
use serde_json::Value;
use std::{
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
    time::Duration,
};

/// SshTunnel's packet bound: a longer line ends the tunnel.
const MAX_PACKET: usize = 65536;

/// What the tunnel reported since the last poll.
#[derive(Debug, PartialEq)]
pub enum Event {
    /// A progress message from the catalog ("Opening SSH tunnel…").
    Status(String),
    /// OpenSSH's prompt, verbatim; empty once answered or withdrawn.
    Prompt(String),
    /// One stderr line, for the connection log.
    Diagnostic(String),
    /// The local endpoint's settings: `url`, `token`, `credential_id`, …
    Ready(Value),
    /// The CLI stopped: before `Ready`, the attempt failed (`Some(-2)` when
    /// canceled); after it, the tunnel closed.
    Ended(Option<i32>),
}

enum Line {
    Out(Vec<u8>),
    Err(String),
    Closed,
}

pub struct SshTunnel {
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    lines: Receiver<Line>,
    prompt_id: Option<String>,
    ready: bool,
    /// The local WebSocket endpoint `Ready` reported (loopback, not a secret).
    endpoint: Option<String>,
    open_streams: u8,
    ended: bool,
}

/// DesktopServers._ssh_arguments.
pub fn arguments(profile: &SavedConnection) -> Vec<String> {
    let mut args = vec!["remote".into(), "connect".into(), "--stdio".into()];
    for (value, option) in [(&profile.initial_session, "--workspace"), (&profile.alias, "--alias")] {
        if !value.is_empty() {
            args.extend([option.into(), value.clone()]);
        }
    }
    args.push(profile.url.trim_start_matches("ssh://").into());
    args
}

/// ClientAuthentication.profile_url for a tunnel's settings: the SSH
/// profile it was opened for.
pub fn profile_url(settings: &Value) -> Option<String> {
    let identity = settings["credential_id"].as_str()?.strip_prefix("ssh:")?;
    (!identity.is_empty() && settings["transient"] == true).then(|| format!("ssh://{identity}"))
}

impl SshTunnel {
    pub fn start(cli: &Path, profile: &SavedConnection) -> std::io::Result<Self> {
        let mut command = Command::new(cli);
        command.args(arguments(profile)).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000); // CREATE_NO_WINDOW
        let mut child = command.spawn()?;
        let (send, lines) = mpsc::channel();
        let stdout = child.stdout.take().expect("piped stdout");
        let stderr = child.stderr.take().expect("piped stderr");
        let out = send.clone();
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let mut line = Vec::new();
                match reader.by_ref().take(MAX_PACKET as u64 + 1).read_until(b'\n', &mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        if out.send(Line::Out(line)).is_err() {
                            return;
                        }
                    }
                }
            }
            let _ = out.send(Line::Closed);
        });
        thread::spawn(move || {
            for line in BufReader::new(stderr).split(b'\n').map_while(Result::ok) {
                let text = String::from_utf8_lossy(&line).trim_end_matches('\r').to_owned();
                if send.send(Line::Err(text)).is_err() {
                    return;
                }
            }
            let _ = send.send(Line::Closed);
        });
        Ok(Self {
            stdin: child.stdin.take(),
            child: Some(child),
            lines,
            prompt_id: None,
            ready: false,
            endpoint: None,
            open_streams: 2,
            ended: false,
        })
    }

    pub fn ready(&self) -> bool {
        self.ready
    }

    /// The tunnel's local WebSocket endpoint while it is open: where a later
    /// sign-in to this server (a checkpoint restore) must connect, since the
    /// profile's `ssh://` URL is not a WebSocket address.
    pub fn endpoint(&self) -> Option<&str> {
        self.endpoint.as_deref().filter(|_| !self.ended)
    }

    /// SshTunnel._process: everything reported since the last call. After
    /// `Ended`, nothing more arrives.
    pub fn poll(&mut self) -> Vec<Event> {
        let mut events = Vec::new();
        while !self.ended {
            let line = match self.lines.try_recv() {
                Ok(line) => line,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => Line::Closed,
            };
            match line {
                Line::Err(text) => events.push(Event::Diagnostic(text)),
                Line::Out(bytes) => {
                    if let Err(()) = self.packet(&bytes, &mut events) {
                        self.finish(Some(-1), &mut events);
                    }
                }
                Line::Closed => {
                    self.open_streams = self.open_streams.saturating_sub(1);
                    if self.open_streams == 0 {
                        let code = self.child.as_mut().and_then(|c| c.wait().ok()).and_then(|s| s.code());
                        self.child = None;
                        self.finish(code.or(Some(-1)), &mut events);
                    }
                }
            }
        }
        events
    }

    fn packet(&mut self, bytes: &[u8], events: &mut Vec<Event>) -> Result<(), ()> {
        if bytes.len() > MAX_PACKET || bytes.last() != Some(&b'\n') {
            return Err(());
        }
        let packet: Value = serde_json::from_slice(bytes).map_err(|_| ())?;
        if let Some(status) = packet.get("status") {
            events.push(Event::Status(status.as_str().map_or_else(|| status.to_string(), str::to_owned)));
        } else if let (Some(prompt), Some(id)) = (packet.get("prompt"), packet.get("id")) {
            self.prompt_id = Some(id.as_str().map_or_else(|| id.to_string(), str::to_owned));
            events.push(Event::Prompt(prompt.as_str().map_or_else(|| prompt.to_string(), str::to_owned)));
        } else if let Some([settings]) = packet["connections"].as_array().map(Vec::as_slice)
            && !self.ready
            && settings.is_object()
        {
            self.ready = true;
            self.endpoint = settings["url"].as_str().filter(|url| !url.is_empty()).map(str::to_owned);
            events.push(Event::Ready(settings.clone()));
        } else {
            return Err(());
        }
        Ok(())
    }

    /// SshTunnel.answer: reply to the open prompt.
    pub fn answer(&mut self, value: &str) -> Vec<Event> {
        let (Some(id), Some(stdin)) = (self.prompt_id.take(), self.stdin.as_mut()) else { return Vec::new() };
        let reply = serde_json::json!({"id": id, "answer": value});
        if writeln!(stdin, "{reply}").and_then(|()| stdin.flush()).is_err() {
            let mut events = Vec::new();
            self.finish(Some(-1), &mut events);
            return events;
        }
        vec![Event::Prompt(String::new())]
    }

    /// SshTunnel.cancel.
    pub fn cancel(&mut self) -> Vec<Event> {
        let mut events = Vec::new();
        self.finish(Some(-2), &mut events);
        events
    }

    fn finish(&mut self, code: Option<i32>, events: &mut Vec<Event>) {
        if self.ended {
            return;
        }
        self.close();
        if self.prompt_id.take().is_some() {
            events.push(Event::Prompt(String::new()));
        }
        events.push(Event::Ended(if self.ready { None } else { code }));
    }

    /// SshTunnel.close: closing stdin stops the CLI; a CLI still running a
    /// moment later is killed.
    fn close(&mut self) {
        self.ended = true;
        self.stdin = None;
        if let Some(mut child) = self.child.take() {
            thread::spawn(move || {
                for _ in 0..30 {
                    if !matches!(child.try_wait(), Ok(None)) {
                        return;
                    }
                    thread::sleep(Duration::from_millis(100));
                }
                let _ = child.kill();
                let _ = child.wait();
            });
        }
    }
}

impl Drop for SshTunnel {
    fn drop(&mut self) {
        self.close();
    }
}

/// SshConnectionLog: a stderr line without terminal escapes.
pub fn log_line(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        match chars.peek() {
            Some('[') => {
                chars.next();
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            Some(']') => {
                chars.next();
                while let Some(c) = chars.next() {
                    if c == '\x07' || (c == '\x1b' && chars.next_if_eq(&'\\').is_some()) {
                        break;
                    }
                }
            }
            _ => out.push(c),
        }
    }
    out
}

/// SshConnectionLog.MAX_CHARACTERS: the log keeps its newest whole lines.
pub fn append_log(log: &mut String, line: &str) {
    const MAX_CHARACTERS: usize = 32768;
    if !log.is_empty() {
        log.push('\n');
    }
    log.push_str(&log_line(line));
    if log.chars().count() > MAX_CHARACTERS {
        let skip = log.chars().count() - MAX_CHARACTERS;
        let start = log.char_indices().nth(skip).map_or(log.len(), |(i, _)| i);
        let kept = &log[start..];
        *log = kept.find('\n').map_or(String::new(), |n| kept[n + 1..].to_owned());
    }
}

/// SshPromptLabel: OpenSSH's familiar prompts in the user's language; other
/// lines (hostnames, fingerprints, provider challenges) stay verbatim.
pub fn prompt_text(raw: &str, language: &str) -> String {
    raw.split('\n').map(|line| prompt_line(line, language)).collect::<Vec<_>>().join("\n")
}

fn fill(language: &str, template: &str, values: &[&str]) -> String {
    let mut text = localization::text(language, template).into_owned();
    for value in values {
        text = text.replacen("%s", value, 1);
    }
    text
}

fn prompt_line(raw: &str, language: &str) -> String {
    let line = raw.trim();
    if matches!(line.to_lowercase().as_str(), "password:" | "account password:") {
        return fill(language, "Account password:", &[]);
    }
    for suffix in ["'s password:", " account password:"] {
        if let Some(account) = line.strip_suffix(suffix) {
            return fill(language, "Account password for %s:", &[account]);
        }
    }
    if let Some(key) = line.strip_prefix("Enter passphrase for key ").and_then(|l| l.strip_suffix(':')) {
        return fill(language, "Passphrase for SSH key %s:", &[key]);
    }
    if let Some(host) = line.strip_prefix("The authenticity of host ").and_then(|l| l.strip_suffix(" can't be established.")) {
        return fill(language, "The authenticity of host %s can't be established.", &[host]);
    }
    if let Some((kind, fingerprint)) = line.trim_end_matches('.').split_once(" key fingerprint is ") {
        return fill(language, "%s key fingerprint: %s", &[kind, fingerprint]);
    }
    match line {
        "This key is not known by any other names." => fill(language, line, &[]),
        "Are you sure you want to continue connecting (yes/no/[fingerprint])?" => {
            fill(language, "Continue connecting? Enter yes, no, or the fingerprint.", &[])
        }
        _ => raw.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn profile(url: &str, alias: &str, session: &str) -> SavedConnection {
        serde_json::from_value(json!({"name": "", "url": url, "alias": alias, "initial_session": session})).unwrap()
    }

    #[test]
    fn arguments_follow_desktop_servers() {
        assert_eq!(arguments(&profile("ssh://me@box", "", "")), ["remote", "connect", "--stdio", "me@box"]);
        assert_eq!(
            arguments(&profile("ssh://box", "lab", "work")),
            ["remote", "connect", "--stdio", "--workspace", "work", "--alias", "lab", "box"]
        );
    }

    #[test]
    fn profile_url_needs_a_transient_ssh_identity() {
        assert_eq!(profile_url(&json!({"credential_id": "ssh:me@box", "transient": true})).as_deref(), Some("ssh://me@box"));
        assert_eq!(profile_url(&json!({"credential_id": "ssh:me@box"})), None);
        assert_eq!(profile_url(&json!({"credential_id": "me@box", "transient": true})), None);
    }

    #[test]
    fn prompts_read_like_ssh_prompt_label() {
        assert_eq!(prompt_text("me@box's password:", "en-US"), "Account password for me@box:");
        assert_eq!(prompt_text("Password:", "en-US"), "Account password:");
        assert_eq!(
            prompt_text("ED25519 key fingerprint is SHA256:abc.\nAre you sure you want to continue connecting (yes/no/[fingerprint])?", "en-US"),
            "ED25519 key fingerprint: SHA256:abc\nContinue connecting? Enter yes, no, or the fingerprint."
        );
        assert_eq!(prompt_text("Verification code:", "en-US"), "Verification code:");
    }

    #[test]
    fn the_log_drops_escapes_and_keeps_whole_newest_lines() {
        assert_eq!(log_line("\x1b[31mred\x1b[0m \x1b]0;title\x07ok"), "red ok");
        let mut log = String::new();
        for _ in 0..5000 {
            append_log(&mut log, "0123456789");
        }
        assert!(log.len() <= 32768 && log.starts_with("0123456789"));
    }

    #[cfg(unix)]
    fn script(body: &str) -> (tempfile::TempDir, std::path::PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("gft");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        (directory, path)
    }

    #[cfg(unix)]
    fn drain(tunnel: &mut SshTunnel, until: impl Fn(&Event) -> bool) -> Vec<Event> {
        let mut seen = Vec::new();
        for _ in 0..200 {
            let events = tunnel.poll();
            let done = events.iter().any(&until);
            seen.extend(events);
            if done {
                return seen;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("tunnel never reported: {seen:?}");
    }

    #[cfg(unix)]
    #[test]
    fn a_prompt_is_answered_then_the_endpoint_arrives() {
        let (_dir, cli) = script(
            r#"echo '{"status":"Checking SSH connection…"}'
echo 'note' >&2
echo '{"prompt":"Password:","id":"p1"}'
read reply
case "$reply" in *'"answer":"secret"'*) ;; *) exit 3;; esac
echo '{"connections":[{"url":"ws://127.0.0.1:9","token":"t","credential_id":"ssh:box","transient":true}]}'
read rest"#,
        );
        let mut tunnel = SshTunnel::start(&cli, &profile("ssh://box", "", "")).unwrap();
        let seen = drain(&mut tunnel, |e| matches!(e, Event::Prompt(p) if !p.is_empty()));
        assert!(seen.contains(&Event::Status("Checking SSH connection…".into())));
        assert_eq!(tunnel.answer("secret"), [Event::Prompt(String::new())]);
        assert_eq!(tunnel.endpoint(), None, "no endpoint before Ready");
        let seen = drain(&mut tunnel, |e| matches!(e, Event::Ready(_)));
        let Some(Event::Ready(settings)) = seen.into_iter().find(|e| matches!(e, Event::Ready(_))) else { unreachable!() };
        assert_eq!(profile_url(&settings).as_deref(), Some("ssh://box"));
        assert_eq!(tunnel.endpoint(), Some("ws://127.0.0.1:9"));
        // Closing stdin ends the CLI; after Ready that is the tunnel ending.
        assert_eq!(tunnel.cancel(), [Event::Ended(None)]);
        assert_eq!(tunnel.endpoint(), None, "a closed tunnel has no endpoint");
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_login_reports_the_exit_code() {
        let (_dir, cli) = script("echo 'Permission denied' >&2\nexit 255");
        let mut tunnel = SshTunnel::start(&cli, &profile("ssh://box", "", "")).unwrap();
        let seen = drain(&mut tunnel, |e| matches!(e, Event::Ended(_)));
        assert!(seen.contains(&Event::Diagnostic("Permission denied".into())));
        assert_eq!(seen.last(), Some(&Event::Ended(Some(255))));
    }

    #[cfg(unix)]
    #[test]
    fn an_unknown_packet_ends_the_attempt() {
        let (_dir, cli) = script("echo '{\"other\":1}'\nsleep 5");
        let mut tunnel = SshTunnel::start(&cli, &profile("ssh://box", "", "")).unwrap();
        assert_eq!(drain(&mut tunnel, |e| matches!(e, Event::Ended(_))).last(), Some(&Event::Ended(Some(-1))));
    }

    #[test]
    fn prompts_localize_account_password_passphrase_and_host_authenticity() {
        assert_eq!(prompt_text("fixture's password:", "ko"), "fixture 계정 비밀번호:");
        assert_eq!(prompt_text("fixture account password:", "ko"), "fixture 계정 비밀번호:");
        assert_eq!(
            prompt_text("Enter passphrase for key '/tmp/id_ed25519':", "en-US"),
            "Passphrase for SSH key '/tmp/id_ed25519':"
        );
        assert_eq!(
            prompt_text(
                "The authenticity of host 'fixture (127.0.0.1)' can't be established.\n\
                 ED25519 key fingerprint is SHA256:abc.\n\
                 This key is not known by any other names.\n\
                 Are you sure you want to continue connecting (yes/no/[fingerprint])?",
                "en-US",
            ),
            "The authenticity of host 'fixture (127.0.0.1)' can't be established.\n\
             ED25519 key fingerprint: SHA256:abc\n\
             This key is not known by any other names.\n\
             Continue connecting? Enter yes, no, or the fingerprint."
        );
    }

    #[test]
    fn append_log_strips_ansi_and_caps_oversized_single_line() {
        let mut log = String::new();
        append_log(&mut log, "Checking SSH connection…");
        append_log(&mut log, "\x1b[31mSSH diagnostic\x1b[0m");
        assert!(log.ends_with("\nSSH diagnostic"), "unexpected log tail: {log:?}");
        assert!(!log.contains('\x1b'));

        append_log(&mut log, &"x".repeat(32768 + 10));
        assert!(
            log.chars().count() <= 32768,
            "oversized single line exceeded retention cap: {} chars",
            log.chars().count()
        );
    }

    #[cfg(unix)]
    #[test]
    fn cancel_while_prompt_open_clears_prompt_and_reports_canceled_exit() {
        let (_dir, cli) = script(
            r#"echo '{"status":"Checking SSH connection…"}'
echo '{"prompt":"fixture'\''s password:","id":"p1"}'
read rest"#,
        );
        let mut tunnel = SshTunnel::start(&cli, &profile("ssh://fixture", "", "")).unwrap();
        let seen = drain(&mut tunnel, |e| matches!(e, Event::Prompt(p) if !p.is_empty()));
        assert!(seen.contains(&Event::Prompt("fixture's password:".into())));
        assert_eq!(tunnel.cancel(), [Event::Prompt(String::new()), Event::Ended(Some(-2))]);
        assert_eq!(tunnel.endpoint(), None);
        assert!(tunnel.poll().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn multi_prompt_handshake_hides_answers_and_expires_endpoint_when_cli_exits() {
        let dir = tempfile::tempdir().unwrap();
        let gate = dir.path().join("exit-gate");
        let (_script_dir, cli) = script(&format!(
            r#"printf '%s\n' '{{"status":"Checking SSH connection…"}}'
printf '%s\n' '{{"prompt":"ED25519 key fingerprint is SHA256:abc.\nAre you sure you want to continue connecting (yes/no/[fingerprint])?","id":"p1"}}'
read r1
case "$r1" in *'"id":"p1"'*) ;; *) exit 11;; esac
case "$r1" in *'"answer":"yes"'*) ;; *) exit 11;; esac
printf '%s\n' '{{"prompt":"Enter passphrase for key '\''/tmp/id'\'':","id":"p2"}}'
read r2
case "$r2" in *'"id":"p2"'*) ;; *) exit 12;; esac
case "$r2" in *'"answer":"fixture-passphrase"'*) ;; *) exit 12;; esac
printf '%s\n' '{{"prompt":"fixture'\''s password:","id":"p3"}}'
read r3
case "$r3" in *'"id":"p3"'*) ;; *) exit 13;; esac
case "$r3" in *'"answer":"fixture-password"'*) ;; *) exit 13;; esac
printf '%s\n' 'Reusing Graffitty' >&2
printf '%s\n' '{{"connections":[{{"url":"ws://127.0.0.1:41234","token":"t","credential_id":"ssh:fixture","transient":true}}]}}'
while [ ! -f '{}' ]; do sleep 0.02; done
exit 1"#,
            gate.display()
        ));
        let mut tunnel = SshTunnel::start(&cli, &profile("ssh://fixture", "", "")).unwrap();
        let mut log = String::new();
        let record = |log: &mut String, events: &[Event]| {
            for event in events {
                if let Event::Diagnostic(line) = event {
                    append_log(log, line);
                }
            }
        };

        let seen = drain(&mut tunnel, |e| matches!(e, Event::Prompt(p) if p.contains("fingerprint")));
        record(&mut log, &seen);
        assert_eq!(tunnel.answer("yes"), [Event::Prompt(String::new())]);

        let seen = drain(&mut tunnel, |e| matches!(e, Event::Prompt(p) if p.contains("passphrase")));
        record(&mut log, &seen);
        assert_eq!(tunnel.answer("fixture-passphrase"), [Event::Prompt(String::new())]);

        let seen = drain(&mut tunnel, |e| matches!(e, Event::Prompt(p) if p.contains("password")));
        record(&mut log, &seen);
        assert_eq!(tunnel.answer("fixture-password"), [Event::Prompt(String::new())]);

        let seen = drain(&mut tunnel, |e| matches!(e, Event::Ready(_)));
        record(&mut log, &seen);
        let Some(Event::Ready(settings)) = seen.into_iter().find(|e| matches!(e, Event::Ready(_))) else { unreachable!() };
        assert_eq!(profile_url(&settings).as_deref(), Some("ssh://fixture"));
        assert_eq!(tunnel.endpoint(), Some("ws://127.0.0.1:41234"));
        if !log.contains("Reusing Graffitty") {
            let diag = drain(&mut tunnel, |e| matches!(e, Event::Diagnostic(line) if line.contains("Reusing Graffitty")));
            record(&mut log, &diag);
        }
        assert!(log.contains("Reusing Graffitty"), "missing diagnostic: {log:?}");
        for forbidden in ["fixture-password", "fixture-passphrase", "credential_id"] {
            assert!(!log.contains(forbidden), "leaked {forbidden} into log: {log:?}");
        }

        // Once the SSH helper exits after Ready, the tunnel reports Ended(None) and clears endpoint.
        std::fs::write(&gate, "stop").unwrap();
        let ended = drain(&mut tunnel, |e| matches!(e, Event::Ended(_)));
        record(&mut log, &ended);
        assert_eq!(ended.last(), Some(&Event::Ended(None)));
        assert_eq!(tunnel.endpoint(), None);
        for forbidden in ["fixture-password", "fixture-passphrase", "credential_id"] {
            assert!(!log.contains(forbidden), "leaked {forbidden} into log: {log:?}");
        }
    }
}
