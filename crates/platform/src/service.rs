//! Keeps terminals alive when systemd runs the session server as a service.
//!
//! systemd ends every process in a service's control group when its main
//! process exits. `setsid` does not leave that group, so an update or a restart
//! would end the terminal holders and everything they run. A transient scope is
//! a group of its own: processes moved there outlive the service.

/// The systemd service whose main process is a session server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Service {
    pub unit: String,
    /// Run by the user's own systemd, which lets us move processes.
    user: bool,
    /// Stopping the service also ends the other processes in its group.
    ends_group: bool,
}

/// The unit in a cgroup path, when the innermost unit is a service, and
/// whether the user's systemd runs it.
#[cfg(any(target_os = "linux", test))]
fn unit(cgroup: &str) -> Option<(&str, bool)> {
    let mut user = false;
    let mut found = None;
    for part in cgroup.split('/') {
        if part.starts_with("user@") && part.ends_with(".service") {
            (user, found) = (true, None);
        } else if part.ends_with(".service") {
            found = Some(part);
        } else if part.ends_with(".scope") {
            found = None;
        }
    }
    found.map(|unit| (unit, user))
}

/// Processes to keep: all of `group` except the server and what it runs
/// itself. Everything below a holder stays with that holder.
#[cfg(any(target_os = "linux", test))]
fn kept(group: &[Process], server: u32) -> Vec<u32> {
    let mut ends = std::collections::HashSet::from([server]);
    loop {
        let more: Vec<u32> = group.iter()
            .filter(|p| !p.holder && ends.contains(&p.parent) && !ends.contains(&p.pid))
            .map(|p| p.pid)
            .collect();
        if more.is_empty() {
            break;
        }
        ends.extend(more);
    }
    group.iter().map(|p| p.pid).filter(|pid| !ends.contains(pid)).collect()
}

#[cfg(any(target_os = "linux", test))]
struct Process {
    pid: u32,
    parent: u32,
    holder: bool,
}

#[cfg(target_os = "linux")]
pub use linux::{escape, of};

/// Only systemd groups processes this way.
#[cfg(not(target_os = "linux"))]
pub fn of(_server: u32) -> Option<Service> {
    None
}

#[cfg(not(target_os = "linux"))]
pub fn escape(_pids: &[u32]) -> Result<(), String> {
    Ok(())
}

#[cfg(not(target_os = "linux"))]
impl Service {
    pub fn keep_terminals(&self, _server: u32) -> Result<Vec<u32>, String> {
        Ok(Vec::new())
    }
    pub fn start(&self, _server: u32, _leftover: &[u32]) -> Result<(), String> {
        Ok(())
    }
    pub fn contains(&self, _pid: u32) -> bool {
        false
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{Process, Service, kept, unit};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Output, Stdio};
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::{Duration, Instant};

    fn cgroup(pid: u32) -> Option<String> {
        fs::read_to_string(format!("/proc/{pid}/cgroup"))
            .ok()?
            .lines()
            .find_map(|line| line.strip_prefix("0::").map(str::to_owned))
    }

    /// Runs a systemd tool. An SSH command or a service may lack the variable
    /// that locates the user's systemd.
    fn run(command: &mut Command) -> Result<Output, String> {
        if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
            command.env("XDG_RUNTIME_DIR", format!("/run/user/{}", unsafe { libc::getuid() }));
        }
        let output = command.stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
        if output.status.success() {
            Ok(output)
        } else {
            Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
        }
    }

    fn systemctl(user: bool) -> Command {
        let mut command = Command::new("systemctl");
        command.arg(if user { "--user" } else { "--system" }).arg("--no-ask-password");
        command
    }

    /// The service that runs `server` as its main process.
    pub fn of(server: u32) -> Option<Service> {
        let cgroup = cgroup(server)?;
        let (unit, user) = unit(&cgroup)?;
        let output = run(systemctl(user).args(["show", unit, "--property=MainPID,KillMode"])).ok()?;
        let text = String::from_utf8_lossy(&output.stdout);
        let value = |name: &str| text.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix('='));
        (value("MainPID")? == server.to_string()).then(|| Service {
            unit: unit.to_owned(),
            user,
            ends_group: matches!(value("KillMode"), Some("control-group" | "mixed")),
        })
    }

    fn members(directory: &Path, found: &mut Vec<u32>) {
        let pids = fs::read_to_string(directory.join("cgroup.procs")).unwrap_or_default();
        found.extend(pids.lines().filter_map(|pid| pid.parse::<u32>().ok()));
        for entry in fs::read_dir(directory).into_iter().flatten().flatten() {
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                members(&entry.path(), found);
            }
        }
    }

    fn process(pid: u32) -> Option<Process> {
        let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        // The name in parentheses may itself contain spaces and parentheses.
        let mut fields = stat.rsplit_once(')')?.1.split_whitespace();
        if fields.next()? == "Z" {
            return None;
        }
        let parent = fields.next()?.parse().ok()?;
        let command = fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
        let mut arguments = command.split(|byte| *byte == 0).skip(1);
        let holder = arguments.next() == Some(b"internal") && arguments.next() == Some(b"holder");
        Some(Process { pid, parent, holder })
    }

    /// Moves `pids` into a new scope of the user's systemd.
    pub fn escape(pids: &[u32]) -> Result<(), String> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let before: Vec<_> = pids.iter().map(|pid| cgroup(*pid)).collect();
        let name = format!(
            "graffitty-terminals-{}-{}.scope",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        run(Command::new("busctl")
            .args(["--user", "call", "org.freedesktop.systemd1", "/org/freedesktop/systemd1"])
            .args(["org.freedesktop.systemd1.Manager", "StartTransientUnit", "ssa(sv)a(sa(sv))"])
            .args([&name, "fail", "3", "Description", "s", "Graffitty terminals"])
            .args(["CollectMode", "s", "inactive-or-failed", "PIDs", "au"])
            .arg(pids.len().to_string())
            .args(pids.iter().map(u32::to_string))
            .arg("0"))?;
        // The call only queues the move.
        let deadline = Instant::now() + Duration::from_secs(3);
        while pids.iter().zip(&before).any(|(pid, before)| before.is_some() && cgroup(*pid) == *before) {
            if Instant::now() >= deadline {
                return Err(format!("systemd did not start {name}"));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(())
    }

    impl Service {
        fn processes(&self, server: u32) -> Vec<Process> {
            let Some(path) = cgroup(server) else { return Vec::new() };
            // The server itself may sit in a child group of the unit.
            let mut root = PathBuf::from("/sys/fs/cgroup");
            for part in path.split('/').filter(|part| !part.is_empty()) {
                root.push(part);
                if part == self.unit {
                    break;
                }
            }
            let mut pids = Vec::new();
            members(&root, &mut pids);
            pids.into_iter().filter_map(process).collect()
        }

        pub fn contains(&self, pid: u32) -> bool {
            cgroup(pid).is_some_and(|path| path.split('/').any(|part| part == self.unit))
        }

        /// Moves the terminals out before the server leaves. Returns the
        /// server's own helpers, which end with it. Fails when the
        /// terminals would end too; the caller must not stop the server then.
        pub fn keep_terminals(&self, server: u32) -> Result<Vec<u32>, String> {
            let mut error = String::new();
            // Programs may start others while we move them.
            for _ in 0..5 {
                let group = self.processes(server);
                let keep = kept(&group, server);
                if keep.is_empty() || !self.ends_group {
                    return Ok(group.iter().map(|p| p.pid).filter(|pid| *pid != server && !keep.contains(pid)).collect());
                }
                if !self.user {
                    error = "it is a system service".into();
                    break;
                }
                // A process that ended meanwhile fails the call; look again.
                error = escape(&keep).err().unwrap_or_else(|| "new programs keep starting".into());
            }
            Err(format!(
                "systemd would end every terminal together with {}, and they could not be moved out of it: {error}",
                self.unit
            ))
        }

        /// Starts the service again as soon as `server` has left, not after
        /// its restart delay. systemd first waits for `leftover`, the
        /// server's helpers, so any that stay are ended here.
        pub fn start(&self, server: u32, leftover: &[u32]) -> Result<(), String> {
            let deadline = Instant::now() + Duration::from_secs(30);
            // Until systemd notices the exit, starting the service does nothing.
            while process(server).is_some() || self.main() == Some(server) {
                if Instant::now() >= deadline {
                    return Err("The session server did not leave in time".into());
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            if self.ends_group {
                let remaining = || leftover.iter().copied().filter(|pid| self.contains(*pid) && process(*pid).is_some());
                let deadline = Instant::now() + Duration::from_secs(1);
                while remaining().next().is_some() && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(20));
                }
                for pid in remaining() {
                    unsafe { libc::kill(pid as i32, libc::SIGKILL) };
                }
            }
            if self.main().is_some_and(|pid| pid != 0) {
                return Ok(()); // systemd was faster.
            }
            // `start` would wait for the restart delay; `restart` does not.
            // A system service may refuse this; its own restart rule applies.
            if let Err(error) = run(systemctl(self.user).args(["restart", "--no-block", &self.unit])) {
                eprintln!("gft: cannot start {}: {error}", self.unit);
            }
            Ok(())
        }

        fn main(&self) -> Option<u32> {
            let output = run(systemctl(self.user).args(["show", &self.unit, "--property=MainPID", "--value"])).ok()?;
            String::from_utf8_lossy(&output.stdout).trim().parse().ok()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_process_directly_in_a_service_belongs_to_it() {
        let user = "/user.slice/user-1000.slice/user@1000.service";
        assert_eq!(unit(&format!("{user}/app.slice/graffitty.service")), Some(("graffitty.service", true)));
        assert_eq!(unit(&format!("{user}/app.slice/graffitty.service/launcher")), Some(("graffitty.service", true)));
        assert_eq!(unit("/system.slice/graffitty.service"), Some(("graffitty.service", false)));
        assert_eq!(unit(&format!("{user}/app.slice/graffitty-terminals-1-0.scope")), None);
        assert_eq!(unit("/user.slice/user-1000.slice/session-3.scope"), None);
        assert_eq!(unit(&format!("{user}/init.scope")), None);
    }

    #[test]
    fn terminals_are_kept_and_the_servers_helpers_are_not() {
        let process = |pid, parent, holder| Process { pid, parent, holder };
        let group = [
            process(10, 1, false),  // server
            process(11, 10, false), // its helper
            process(12, 11, false), // and that helper's child
            process(20, 10, true),  // a holder this server started
            process(21, 20, false),
            process(30, 1, true), // a holder an earlier server started
            process(31, 30, false),
            process(40, 1, false), // a program that left its terminal
        ];
        assert_eq!(kept(&group, 10), [20, 21, 30, 31, 40]);
    }
}
