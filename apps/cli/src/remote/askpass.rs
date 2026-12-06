//! OpenSSH requests interactive input from the desktop that owns its stdin pipe.
use super::Error;
use graffitty_session_transport::local_json::{Listener, Stream};
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, BufReader, Write},
    path::PathBuf,
    process::Command,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

const ENDPOINT: &str = "GFT_SSH_ASKPASS_ENDPOINT";
const TOKEN: &str = "GFT_SSH_ASKPASS_TOKEN";
struct Helper {
    executable: PathBuf,
    endpoint: String,
    token: String,
    #[cfg(unix)]
    control: String,
}
static HELPER: OnceLock<Helper> = OnceLock::new();

pub(super) fn progress(message: &str) {
    if HELPER.get().is_some() {
        println!("{}", json!({"status": message}));
    }
}

pub(super) fn configure(command: &mut Command) {
    if let Some(helper) = HELPER.get() {
        command
            .env("SSH_ASKPASS", &helper.executable)
            .env("SSH_ASKPASS_REQUIRE", "force")
            .env(ENDPOINT, &helper.endpoint)
            .env(TOKEN, &helper.token)
            .args(["-o", "BatchMode=no"])
            .stdin(std::process::Stdio::null());
        #[cfg(unix)]
        command.args([
            "-o",
            "ControlMaster=auto",
            "-o",
            "ControlPersist=10",
            "-o",
            &helper.control,
        ]);
    }
}

fn read_packet(input: impl BufRead) -> io::Result<Value> {
    let mut line = Vec::new();
    input.take(65536).read_until(b'\n', &mut line)?;
    if line.last() != Some(&b'\n') {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(serde_json::from_slice(&line)?)
}

pub(crate) fn answer() -> Option<Result<(), Error>> {
    let endpoint = std::env::var(ENDPOINT).ok()?;
    Some((|| {
        let mut stream = Stream::connect(&endpoint)?;
        writeln!(
            stream,
            "{}",
            json!({"token": std::env::var(TOKEN)?, "prompt": std::env::args().nth(1).ok_or("Missing SSH prompt")?})
        )?;
        let reply = read_packet(BufReader::new(stream))?;
        println!("{}", reply.as_str().ok_or("SSH prompt canceled")?);
        Ok(())
    })())
}

pub(super) struct PromptSession {
    _directory: tempfile::TempDir,
    #[cfg(unix)]
    master: Option<std::process::Child>,
}

#[cfg(unix)]
impl PromptSession {
    pub(super) fn open_master(&mut self, host: &str, running: &AtomicBool) -> Result<(), Error> {
        // Own a foreground transport. A multiplexed -N client can request a
        // session from an existing master, which opens the Windows login shell.
        let mut command = Command::new("ssh");
        command.args(["-N", "-T", "-o", "ControlMaster=yes", "-o", "ControlPersist=no",
            "-o", "ForkAfterAuthentication=no", "-o", "ConnectTimeout=15",
            "-o", "ServerAliveInterval=15", "-o", "ServerAliveCountMax=3"]);
        configure(&mut command);
        self.master = Some(command.arg(host).stdout(std::process::Stdio::null()).spawn()?);
        let child = self.master.as_mut().unwrap();
        while !self._directory.path().join("ssh").exists() {
            if let Some(status) = child.try_wait()? {
                return Err(format!("SSH authentication failed ({status})").into());
            }
            if !running.load(Ordering::Relaxed) {
                return Err("SSH connection canceled".into());
            }
            thread::sleep(Duration::from_millis(25));
        }
        Ok(())
    }

    pub(super) fn forward(&mut self, host: &str, address: &str) -> Result<std::process::Child, Error> {
        let status = Command::new("ssh").arg("-S").arg(self._directory.path().join("ssh"))
            .args(["-O", "forward", "-L", address, host])
            .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).status()?;
        if !status.success() {
            return Err(format!("SSH forwarding failed ({status})").into());
        }
        Ok(self.master.take().expect("authenticated SSH master"))
    }
}

#[cfg(unix)]
impl Drop for PromptSession {
    fn drop(&mut self) {
        if let Some(child) = &mut self.master {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

pub(super) fn start(_host: &str, running: Arc<AtomicBool>) -> Result<PromptSession, Error> {
    let directory = tempfile::Builder::new().prefix("gft-ssh-").tempdir()?;
    let listener = Listener::bind(directory.path())?;
    let token = uuid::Uuid::new_v4().to_string();
    HELPER
        .set(Helper {
            executable: std::env::current_exe()?,
            #[cfg(unix)]
            control: format!("ControlPath=\"{}\"", directory.path().join("ssh").display()),
            endpoint: listener.endpoint(directory.path())?,
            token: token.clone(),
        })
        .map_err(|_| "SSH prompt service already started")?;
    let (send, answers) = mpsc::channel();
    thread::spawn(move || {
        let mut input = io::stdin().lock();
        while let Ok(reply) = read_packet(&mut input) {
            if send.send(reply).is_err() {
                break;
            }
        }
        running.store(false, Ordering::Relaxed);
    });
    thread::spawn(move || {
        while let Ok(mut stream) = listener.accept() {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let Ok(request) = read_packet(BufReader::new(&mut stream)) else {
                continue;
            };
            if request["token"].as_str() != Some(&token) {
                continue;
            }
            let Some(prompt) = request["prompt"].as_str() else {
                continue;
            };
            let id = uuid::Uuid::new_v4().to_string();
            println!("{}", json!({"prompt": prompt, "id": id}));
            while let Ok(reply) = answers.recv() {
                if reply["id"].as_str() == Some(&id) {
                    let _ = writeln!(stream, "{}", reply["answer"]);
                    break;
                }
            }
        }
    });
    Ok(PromptSession {
        _directory: directory,
        #[cfg(unix)]
        master: None,
    })
}
