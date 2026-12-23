"""Several apps and servers in one case, and what outlives them."""
import base64
import json
import os
import socket
import struct
import subprocess
import threading
import time
from urllib.parse import urlsplit

from harness import APP, GFT, Failed, Test


class App(Test):
    """One more private app. `session` is how its command line names a session
    ("" when it names none), `cwd` where it starts, and `server` another test
    whose server it uses in place of its own."""
    def __init__(self, t, name, session="--workspace=main", cwd=None, server=None, **options):
        super().__init__(f"{t.name}: {name}", t.folder / name, False, **options)
        self.checks, self.allowed = t.checks, t.allowed
        self.session, self.cwd, self.other = session, cwd, server
        self.dialogs = 0  # Windows seen while starting that are no workspace.

    def launch(self, *args):
        self.socket.unlink(missing_ok=True)
        if self.other:
            # A copy in a folder of its own: beside the original, this launch
            # would only open a window in the app already running there.
            copy = self.home / "joined" / "server.json"
            copy.parent.mkdir(mode=0o700, exist_ok=True)
            copy.write_text(self.other.server.descriptor.read_text())
            copy.chmod(0o600)
            self.env["GRAFFITTY_SERVER_DESCRIPTOR"] = str(copy)
        self.log = (self.folder / "app.log").open("a")
        named = [self.session] if self.session else []
        self.process = subprocess.Popen(
            [str(APP), f"--e2e-socket={self.socket}", *named, *self.args, *args],
            env=self.env, cwd=self.cwd or self.home / "home", stdin=subprocess.DEVNULL, stdout=self.log, stderr=self.log)
        self.link = self.wait(self._connect, "The app opens its test connection", 40, quiet=True)
        self.window = None
        def ready():
            self.dialogs += sum(not w["desktop"] for w in self.windows())
            return self.state()["ready"]
        self.wait(ready, "The first terminal is ready", 40, quiet=True)
        self.settle()

    def again(self, session="", *args):
        """Start the app once more; its server and shells live on."""
        self.stop()
        self.session = session
        self.launch(*args)

    def stop(self):
        """Close the app alone, as a crash of its window would."""
        self.process.terminate()
        self.process.wait(10)
        self.log.close()


def end_video(t):
    """Call it before the main app quits: a frame cut short fails the recorder."""
    if t.recorder:
        t.recorder.stop()
        if t.recorder.error:
            t.check(False, f"Recording failed: {t.recorder.error!r}")
        t.recorder = None


def alive(pid):
    try:
        os.kill(pid, 0)
        return True
    except ProcessLookupError:
        return False


def quits(t, what="The app quits by itself", seconds=10):
    t.wait(lambda: t.process.poll() is not None, what, seconds)
    t.check(t.process.returncode == 0, f"It ends cleanly (exit code {t.process.returncode})")


def server_ends(t, shells, seconds=5):
    """The server's own end, seen before the test cleans anything up."""
    server = t.server
    t.wait(lambda: server.process.poll() is not None, f"The server ends within {seconds} s", seconds)
    t.check(server.process.returncode == 0, f"The server ends cleanly (exit code {server.process.returncode})")
    t.check(not server.descriptor.exists(), "Nothing advertises the server any more")
    t.soon(lambda: not any(map(alive, shells)), "Every shell has ended")


def outside(t, *args, ok=True):
    """`gft` in a terminal that is not Graffitty's. Never `session attach` or
    `session new` here: outside a pane they start the user's app."""
    assert args[:2] not in (("session", "attach"), ("session", "new")), args
    done = subprocess.run([str(GFT), *args], env=t.env, capture_output=True, text=True, timeout=20)
    if ok and done.returncode:
        raise Failed(f"gft {' '.join(args)}: {done.stderr.strip() or done.stdout.strip()}")
    return done.stdout if ok else done


def sessions(t):
    """The server's live sessions by name, or by id when they have none."""
    return {row.get("name") or row["id"]: row for row in json.loads(outside(t, "session", "list", "--json"))}


def new_session(t, name):
    """A detached session, made by `gft` in the focused terminal."""
    t.pane_env = None  # The terminal it read last may have closed.
    (t.home / "pane-env").unlink(missing_ok=True)
    t.gft("session", "new", "-d", "-s", name, "-c", str(t.home / "home"))


class Peer:
    """A bare client of the server, on its private socket or on `url`."""
    def __init__(self, t, workspace="main", url=None):
        local = json.loads(t.server.descriptor.read_text())["local"]
        self.web, self.count = url is not None, 0
        if self.web:
            at = urlsplit(url)
            self.link = socket.create_connection((at.hostname, at.port), 10)
            key = base64.b64encode(os.urandom(16)).decode()
            self.link.sendall(f"GET {at.path or '/'} HTTP/1.1\r\nHost: {at.netloc}\r\nUpgrade: websocket\r\n"
                              f"Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n".encode())
            head = b""
            while not head.endswith(b"\r\n\r\n"):
                head += self.exact(1)
            if b" 101 " not in head.splitlines()[0]:
                raise Failed(f"The server answers {head.splitlines()[0]!r}")
        else:
            self.link = socket.socket(socket.AF_UNIX)
            self.link.settimeout(10)
            self.link.connect(local["url"].removeprefix("ipc://"))
        self.send(type="auth_local", version=1, token=local["token"], workspace=workspace, features=[])
        self.workspace = self.until(lambda m: m.get("type") == "ready")["workspace"]
        self.topology = self.until(lambda m: m.get("type") == "topology")

    def exact(self, size):
        data = b""
        while len(data) < size:
            part = self.link.recv(size - len(data))
            if not part:
                raise EOFError("The server hung up")
            data += part
        return data

    def send(self, **message):
        data = json.dumps(message).encode()
        if not self.web:
            return self.link.sendall(b"\1" + struct.pack("<I", len(data)) + data)
        mask = os.urandom(4)
        size = bytes([0x80 | len(data)]) if len(data) < 126 else b"\xfe" + struct.pack(">H", len(data))
        self.link.sendall(b"\x81" + size + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(data)))

    def read(self):
        if not self.web:
            kind, size = struct.unpack("<BI", self.exact(5))
            data = self.exact(size)
            return json.loads(data) if kind == 1 else {}
        kind, size = self.exact(2)
        if size >= 126:
            size = int.from_bytes(self.exact(2 if size == 126 else 8), "big")
        data = self.exact(size)
        return json.loads(data) if kind == 0x81 else {}

    def until(self, wanted, seconds=10):
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            message = self.read()
            if wanted(message):
                return message
        raise Failed("The server sends no such reply")

    def listen(self):
        """Keep reading, as a live client does: the server drops one that does
        not. Returns the list that fills with its messages."""
        heard = []

        def loop():
            try:
                while True:
                    heard.append(self.read())
            except (OSError, EOFError):
                pass
        self.link.settimeout(None)
        threading.Thread(target=loop, daemon=True).start()
        return heard

    def ask(self, kind, **params):
        self.count += 1
        self.send(type=kind, request=self.count, **params)
        return self.until(lambda m: m.get("request") == self.count)

    def close(self):
        self.link.close()
