"""A computer reached through real OpenSSH: a private `sshd` on this Mac with
keys, settings and a home folder of its own. The person's SSH setup is never read."""
import getpass
import json
import os
import pty
import shutil
import signal
import subprocess
import time

from harness import GFT, free_port

URL, PASSPHRASE, PASSWORD = "ssh://fixture", "fixture-passphrase", "fixture-password"
OWN = "far-server-password"  # The password of the far Graffitty server itself.


def script(path, text):
    path.write_text("#!/bin/sh\n" + text)
    path.chmod(0o700)


class Typed:
    """A command in a terminal of its own, answered as a person types."""
    def __init__(self, command, env):
        self.shown, self.read = "", 0
        self.pid, self.terminal = pty.fork()
        if self.pid == 0:
            os.execvpe(command[0], command, env)
        os.set_blocking(self.terminal, False)
        self.code = None

    def __enter__(self):
        return self

    def look(self):
        """Everything it has written so far."""
        try:
            self.shown += os.read(self.terminal, 65536).decode(errors="replace")
        except (BlockingIOError, OSError):
            pass
        return self.shown

    def until(self, text, seconds=30):
        """Wait for `text` after the last one found."""
        end = time.monotonic() + seconds
        while (at := self.look().find(text, self.read)) < 0:
            if time.monotonic() > end:
                raise RuntimeError(f"The terminal never showed {text!r}: {self.shown[-400:]!r}")
            time.sleep(.03)
        self.read = at + len(text)

    def answer(self, prompt, text):
        self.until(prompt)
        time.sleep(.2)  # The echo is off by then.
        os.write(self.terminal, text.encode() + b"\n")

    def wait(self, seconds=15):
        end = time.monotonic() + seconds
        while self.code is None and time.monotonic() < end:
            self.look()
            done, status = os.waitpid(self.pid, os.WNOHANG)
            if done:
                self.code = os.waitstatus_to_exitcode(status)
            time.sleep(.03)
        return self.code

    def __exit__(self, *_):
        if self.code is None:
            os.kill(self.pid, signal.SIGINT)
            if self.wait(10) is None:
                os.kill(self.pid, signal.SIGKILL)
                self.wait()
        os.close(self.terminal)


class Computer:
    """`ask`: an unknown host, a key with a passphrase and an account password,
    so SSH has three questions. Without it SSH has none, or only `password`."""
    def __init__(self, t, ask=False, password=False, log_lines=0):
        self.t, self.home = t, t.home / "far"
        top = self.top = t.home / "ssh"
        top.mkdir(mode=0o700)
        self.home.mkdir()
        self.asked_file, self.password = top / "asked", top / "password"
        self.asked_file.touch()
        for name in ("host", "identity"):
            subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", PASSPHRASE if ask and name == "identity" else "", "-f", str(top / name)], check=True)
        # The far computer's gft and server, away from this case's own.
        folders = {"STATE": ".local/state", "CONFIG": ".config", "DATA": ".local/share", "CACHE": ".cache"}
        script(top / "login", f"export HOME='{self.home}' SHELL=/bin/sh\n" +
               "".join(f"export XDG_{kind}_HOME='{self.home}/{folder}'\n" for kind, folder in folders.items()) +
               'exec /bin/sh -c "$SSH_ORIGINAL_COMMAND"\n')
        self.descriptor = self.home / ".local/state/graffitty/server.json"
        tools = self.home / ".local/bin"
        tools.mkdir(parents=True)
        (tools / "gft").symlink_to(GFT)
        port, user = free_port(), getpass.getuser()
        (top / "sshd_config").write_text(
            f"Port {port}\nListenAddress 127.0.0.1\nHostKey {top}/host\nPidFile {top}/sshd.pid\nAuthorizedKeysFile {top}/identity.pub\n"
            f"StrictModes no\nPasswordAuthentication no\nKbdInteractiveAuthentication no\nUsePAM no\nAllowUsers {user}\n"
            f"AllowTcpForwarding yes\nForceCommand {top}/login\nLogLevel ERROR\n")
        known = top / "known_hosts"
        known.write_text("" if ask else f"[127.0.0.1]:{port} " + (top / "host.pub").read_text())
        (top / "ssh_config").write_text(
            f"Host fixture\n  HostName 127.0.0.1\n  Port {port}\n  User {user}\n  IdentityFile {top}/identity\n  IdentitiesOnly yes\n"
            f"  IdentityAgent none\n  UserKnownHostsFile {known}\n  GlobalKnownHostsFile /dev/null\n  StrictHostKeyChecking {'ask' if ask else 'yes'}\n")
        # Writes down each question, then lets the app answer it.
        script(top / "ask", f"printf '%s\\n' \"$1\" | tr '\\n' ' ' >> '{self.asked_file}'; echo >> '{self.asked_file}'\nexec \"$APP_ASKPASS\" \"$@\"\n")
        # `ssh` is OpenSSH itself with these settings. The account password is
        # asked here: a real one would be the person's own.
        bin_ = top / "bin"
        bin_.mkdir()
        script(bin_ / "ssh", f"export APP_ASKPASS=\"$SSH_ASKPASS\" SSH_ASKPASS='{top}/ask'\n"
               f"if [ \"$1\" = -N ] || [ \"$3\" = -N ]; then\n"
               f"  i=0; while [ $i -lt {log_lines} ]; do echo \"Log line $i\" >&2; i=$((i+1)); done\n"
               f"  if [ -e '{self.password}' ]; then\n"
               f"  reply=$(\"$SSH_ASKPASS\" 'fixture account password:') || exit 1\n  [ \"$reply\" = '{PASSWORD}' ] || exit 1\n  fi\nfi\n"
               f"exec /usr/bin/ssh -F '{top}/ssh_config' \"$@\"\n")
        if ask or password:
            self.password.touch()
        self.log = (t.folder / "sshd.log").open("w")
        self.daemon = subprocess.Popen([shutil.which("sshd") or "/usr/sbin/sshd", "-D", "-e", "-f", str(top / "sshd_config")],
                                       env={"PATH": os.environ["PATH"]}, stdout=self.log, stderr=self.log)
        t.env.update(PATH=f"{bin_}:{os.environ['PATH']}", SSH_AUTH_SOCK=str(top / "no-agent"))

    def __enter__(self):
        time.sleep(.3)
        self.t.need(self.daemon.poll() is None, "A private SSH server runs")
        return self

    def save(self, name):
        """Setup: the app already knows this server."""
        state = self.t.home / "state/graffitty"
        state.mkdir(parents=True, exist_ok=True)
        (state / "remote-connections.json").write_text(json.dumps([{"url": URL, "name": name}]))

    def set_password(self):
        """Setup: `gft server --set-password` on the far computer."""
        home = str(self.home)
        env = {"HOME": home, "PATH": os.environ["PATH"], "SHELL": "/bin/sh", **{f"XDG_{k}_HOME": f"{home}/{v}" for k, v in
               {"STATE": ".local/state", "CONFIG": ".config", "DATA": ".local/share", "CACHE": ".cache"}.items()}}
        with Typed([str(GFT), "server", "--set-password"], env) as typed:
            for prompt in ("New remote password: ", "Confirm password: "):
                typed.answer(prompt, OWN)
            return typed.wait() == 0

    def asked(self):
        """Every question SSH has asked."""
        return self.asked_file.read_text().splitlines()

    def __exit__(self, *_):
        if self.descriptor.exists():
            pid = json.loads(self.descriptor.read_text())["pid"]
            os.kill(pid, signal.SIGTERM)
            until = time.monotonic() + 10
            while self.descriptor.exists() and time.monotonic() < until:
                time.sleep(.05)
        self.daemon.terminate()
        self.daemon.wait(10)
        self.log.close()
