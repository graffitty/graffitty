//! The session actor submits bounded work and consumes completed observations.
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::{Duration, Instant},
};

struct Request {
    cli: String,
    key: String,
    body: Value,
}

struct Job {
    queue_add: bool,
    child: Child,
    input: PathBuf,
    output: PathBuf,
    started: Instant,
}

impl Job {
    fn launch(cli: &str, body: Value, directory: &Path) -> io::Result<Self> {
        let input = directory.join(format!("{}.json", uuid::Uuid::new_v4().simple()));
        let output = input.with_extension("out");
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let launch = || {
            options
                .open(&input)?
                .write_all(body.to_string().as_bytes())?;
            let mut worker = Command::new(cli);
            #[cfg(unix)]
            if body["op"] == "codex_queue" {
                use std::os::unix::process::CommandExt;
                worker.process_group(0);
            }
            worker.args(["internal", "agent-worker", "--request"])
                .arg(&input)
                .stdin(Stdio::null())
                .stdout(options.open(&output)?)
                .stderr(Stdio::null())
                .spawn()
        };
        match launch() {
            Ok(child) => Ok(Self {
                queue_add: body["op"] == "codex_queue",
                child,
                input,
                output,
                started: Instant::now(),
            }),
            Err(e) => {
                let _ = fs::remove_file(&input);
                let _ = fs::remove_file(&output);
                Err(e)
            }
        }
    }

    fn result(&mut self, settings: &crate::settings::Workers) -> io::Result<Option<Value>> {
        #[cfg(unix)]
        let exited = if self.queue_add {
            // Keep the group leader waitable through cleanup. Reaping here
            // would allow the kernel to reuse its PID before we signal the group.
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            let status = unsafe {
                libc::waitid(libc::P_PID, self.child.id() as libc::id_t, &mut info,
                    libc::WEXITED | libc::WNOHANG | libc::WNOWAIT)
            };
            if status == -1 { return Err(io::Error::last_os_error()); }
            unsafe { info.si_pid() != 0 }
        } else { self.child.try_wait()?.is_some() };
        #[cfg(not(unix))]
        let exited = self.child.try_wait()?.is_some();
        if !exited {
            if self.started.elapsed() < Duration::from_secs(settings.timeout_seconds) { return Ok(None); }
            return Err(io::Error::new(io::ErrorKind::TimedOut, "Agent helper timed out"));
        }
        let mut bytes = vec![];
        fs::File::open(&self.output)?
            .take(settings.output_bytes as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > settings.output_bytes {
            return Err(io::Error::other("Agent helper output exceeded limit"));
        }
        Ok(Some(serde_json::from_slice(&bytes)?))
    }

    fn stop(&mut self) {
        #[cfg(unix)]
        if self.queue_add {
            // The unreaped leader pins the private group even if it crashed.
            unsafe { libc::killpg(self.child.id() as i32, libc::SIGKILL); }
            let _ = self.child.wait();
            self.queue_add = false;
            return;
        }
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.stop();
        let _ = fs::remove_file(&self.input);
        let _ = fs::remove_file(&self.output);
    }
}

fn error(e: io::Error) -> Value {
    json!({"error":{"message":e.to_string()}})
}

fn manage(
    directory: PathBuf,
    settings: crate::settings::Workers,
    requests: Receiver<Request>,
    replies: Sender<(String, Value)>,
) {
    let mut jobs: HashMap<String, Job> = HashMap::new();
    loop {
        let next = if jobs.is_empty() {
            requests
                .recv()
                .map_err(|_| mpsc::RecvTimeoutError::Disconnected)
        } else {
            requests.recv_timeout(Duration::from_millis(10))
        };
        match next {
            Ok(r) => match Job::launch(&r.cli, r.body, &directory) {
                Ok(job) => {
                    jobs.insert(r.key, job);
                }
                Err(e) => {
                    let _ = replies.send((r.key, error(e)));
                }
            },
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => (),
        }
        jobs.retain(|key, job| {
            let result = match job.result(&settings) {
                Ok(None) => return true,
                Ok(Some(value)) => value,
                Err(_) if job.queue_add => json!({"acceptanceUnconfirmed":true}),
                Err(e) => error(e),
            };
            if job.queue_add { job.stop(); }
            let _ = replies.send((key.clone(), result));
            false
        });
    }
    drop(jobs);
    let _ = fs::remove_dir(&directory);
}

pub struct Workers {
    capacity: usize,
    active: HashMap<String, Value>,
    requests: Option<Sender<Request>>,
    apps: Option<Sender<Value>>,
    replies: Receiver<(String, Value)>,
    threads: Vec<thread::JoinHandle<()>>,
}

impl Workers {
    /// A queue add may already have succeeded while its reply awaits polling.
    pub fn codex_adds(&self) -> impl Iterator<Item = &Value> {
        self.active.iter().filter_map(|(key, context)| {
            (key.starts_with("deliver:") && context["target"]["provider"] == "codex").then_some(context)
        })
    }

    pub fn new(
        parent: &Path,
        settings: crate::settings::Workers,
        foreground: fn(&Value) -> Value,
    ) -> io::Result<Self> {
        let directory = parent.join(format!("workers-{}", uuid::Uuid::new_v4().simple()));
        fs::create_dir_all(&directory)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))?;
        }
        let (requests, rx) = mpsc::channel();
        let (apps, roots) = mpsc::channel();
        let (tx, replies) = mpsc::channel();
        let app_replies = tx.clone();
        let capacity = settings.concurrency;
        let manager = thread::Builder::new()
            .name("agent-workers".into())
            .spawn(move || manage(directory, settings, rx, tx))?;
        // Provider I/O and timeouts proceed even during a large foreground sample.
        let reader = thread::Builder::new()
            .name("foreground-apps".into())
            .spawn(move || {
                for roots in roots {
                    let _ = app_replies.send(("foreground_apps".into(), foreground(&roots)));
                }
            })?;
        Ok(Self {
            capacity,
            active: HashMap::new(),
            requests: Some(requests),
            apps: Some(apps),
            replies,
            threads: vec![manager, reader],
        })
    }

    pub fn busy(&self, key: &str) -> bool {
        self.active.contains_key(key)
    }

    fn available(&self, key: &str) -> bool {
        self.active.len() < self.capacity && !self.busy(key)
    }

    pub fn start(&mut self, cli: &str, key: String, body: Value, context: Value) -> bool {
        if !self.available(&key) {
            return false;
        }
        let request = Request {
            cli: cli.into(),
            key: key.clone(),
            body,
        };
        if self.requests.as_ref().unwrap().send(request).is_err() {
            return false;
        }
        self.active.insert(key, context);
        true
    }

    pub fn foreground(&mut self, roots: Value) -> bool {
        let key = "foreground_apps";
        if !self.available(key) || self.apps.as_ref().unwrap().send(roots.clone()).is_err() {
            return false;
        }
        self.active.insert(key.into(), roots);
        true
    }

    pub fn transfer_deliveries(&mut self, source: &str, target: &str, moved: &std::collections::HashSet<u64>) {
        for (key, context) in &mut self.active {
            if key.starts_with("deliver:") || key.starts_with("cancel:") {
                crate::native_delivery::move_record(context, source, target, moved);
            }
        }
    }

    pub fn poll(&mut self) -> Vec<(String, Value, Value)> {
        self.replies
            .try_iter()
            .filter_map(|(key, result)| {
                let context = self.active.remove(&key)?;
                Some((key, context, result))
            })
            .collect()
    }
}

impl Drop for Workers {
    fn drop(&mut self) {
        self.requests.take();
        self.apps.take();
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn reply(workers: &mut Workers) -> (String, Value, Value) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(reply) = workers.poll().pop() {
                return reply;
            }
            assert!(Instant::now() < deadline, "worker did not finish");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn slots_preserve_context_and_return_after_success_failure_or_timeout() {
        let root = std::env::temp_dir().join(format!("worker-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let cli = root.join("helper");
        let mut workers = Workers::new(
            &root,
            crate::settings::Workers {
                concurrency: 1,
                timeout_seconds: 1,
                output_bytes: 100,
            },
            Value::clone,
        )
        .unwrap();
        // Results carry the frontend-owned context even when the subprocess
        // had already started before a tab transfer.
        for key in ["deliver:2", "cancel:event"] {
            workers.active.insert(key.into(), json!({"id":2,"workspace":"one","target":{"session_id":"original"}}));
        }
        workers.transfer_deliveries("one", "two", &std::collections::HashSet::from([2]));
        for key in ["deliver:2", "cancel:event"] {
            assert_eq!(workers.active.remove(key).unwrap(), json!({"id":2,"workspace":"two","target":{"session_id":"original"}}));
        }
        assert!(workers.foreground(json!(["pane"])));
        assert!(!workers.foreground(Value::Null));
        assert!(!workers.start("", "scan".into(), Value::Null, Value::Null));
        assert_eq!(
            reply(&mut workers),
            ("foreground_apps".into(), json!(["pane"]), json!(["pane"]))
        );

        let run = |w: &mut Workers| {
            assert!(w.start(cli.to_str().unwrap(), "scan".into(), Value::Null, json!(42)));
            let (key, context, result) = reply(w);
            assert_eq!((key.as_str(), context), ("scan", json!(42)));
            result
        };
        assert!(run(&mut workers)["error"].is_object(), "missing executable");
        fs::write(
            &cli,
            "#!/bin/sh\necho '{\"error\":{\"message\":\"provider error\"}}'\nexit 1\n",
        )
        .unwrap();
        fs::set_permissions(&cli, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(run(&mut workers)["error"]["message"], "provider error");
        fs::write(&cli, "#!/bin/sh\necho $$ > \"$0.pid\"\nexec sleep 30\n").unwrap();
        assert_eq!(
            run(&mut workers)["error"]["message"],
            "Agent helper timed out"
        );
        for parent_exit in ["wait", "exit 1"] {
            let script = format!("#!/bin/sh\n(cp \"$4\" \"$0.admitted\"; while [ ! -f \"$0.release\" ]; do sleep .02; done; touch \"$0.committed\") &\nwhile [ ! -f \"$0.admitted\" ]; do sleep .02; done\n{parent_exit}\n");
            fs::write(&cli, script).unwrap();
            let context = json!({"event":{"event_id":"tracked"}});
            assert!(workers.start(cli.to_str().unwrap(), "deliver:2".into(), json!({"op":"codex_queue","event_id":"tracked"}), context.clone()));
            let (_, original, result) = reply(&mut workers);
            assert_eq!(result, json!({"acceptanceUnconfirmed":true}));
            let admitted: Value = serde_json::from_slice(&fs::read(cli.with_extension("admitted")).unwrap()).unwrap();
            assert_eq!(admitted["event_id"], original["event"]["event_id"]);
            fs::write(cli.with_extension("release"), "").unwrap();
            thread::sleep(Duration::from_millis(150));
            assert!(!cli.with_extension("committed").exists(), "surviving add helper after {parent_exit}");
            for suffix in ["admitted", "release"] { fs::remove_file(cli.with_extension(suffix)).unwrap(); }
        }
        drop(workers);
        let pid: i32 = fs::read_to_string(cli.with_extension("pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
        assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH));
        assert!(
            !fs::read_dir(&root)
                .unwrap()
                .any(|e| e.unwrap().path().is_dir())
        );
        fs::remove_dir_all(root).unwrap();
    }
}
