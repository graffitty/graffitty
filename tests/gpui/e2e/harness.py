"""Drive the windowless GPUI app: a person's input, what the app shows, and checks.

A case is a file in `cases/<suite>/` with `def play(t)`. `t` is a `Test`."""
import json
import math
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
from contextlib import contextmanager

from PIL import Image, ImageChops

from overlay import Overlay

ROOT = Path(__file__).resolve().parents[3]
sys.path[:0] = [str(ROOT / "tests/support"), str(ROOT / "tools")]
from av1 import check_encoder, encoder_args  # noqa: E402
from e2e_server import PrivateServer  # noqa: E402

TARGET = Path(os.environ.get("CARGO_TARGET_DIR") or ROOT / "target") / "e2e"
WINDOWS = os.name == "nt"
EXE = ".exe" if WINDOWS else ""
APP = Path(os.environ.get("GRAFFITTY_E2E_APP") or TARGET / f"graffitty-gpui{EXE}")
# Never the app's own host: only this copy cannot show windows.
CHROMIUM = ROOT / "dist/chromium-windows/graffitty_chromium.exe" if WINDOWS else TARGET / "Chromium GPU Host.app/Contents/MacOS/probe"
GFT = Path(os.environ.get("GRAFFITTY_TEST_SERVER") or TARGET / f"gft{EXE}")
FPS = 12
SYMBOLS = {"cmd": "⌘", "ctrl": "⌃", "alt": "⌥", "shift": "⇧"}


def address(pane):
    """A pane's address: t3 for a terminal, c1 for a browser."""
    return f"c{pane - (1 << 32)}" if pane > 1 << 32 else f"t{pane}"


def number(address):
    """The app's number for a pane's address."""
    return int(address[1:]) + (1 << 32 if address[0] == "c" else 0)


class Failed(Exception):
    """The case cannot go on after a failed check."""


class Link:
    """One connection to the app's test socket (`frontends/gpui/src/e2e.rs`)."""
    def __init__(self, path):
        if WINDOWS:  # The file names a loopback port and the key it asks for first.
            port, key = Path(path).read_text().split()
            self.socket = socket.create_connection(("127.0.0.1", int(port)), 30)
            self.socket.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
            self.socket.sendall(key.encode() + b"\n")
        else:
            self.socket = socket.socket(socket.AF_UNIX)
            self.socket.settimeout(30)
            self.socket.connect(str(path))
        self.file = self.socket.makefile("rb")

    def ask(self, do, **params):
        self.socket.sendall(json.dumps({"do": do, **params}).encode() + b"\n")
        line = self.file.readline()
        if not line:
            raise RuntimeError(f"The app closed during {do!r}")
        reply = json.loads(line)
        if "binary" in reply:
            reply["binary"] = self.file.read(reply["binary"])
        if "error" in reply:
            raise RuntimeError(f"{do}: {reply['error']}")
        return reply


class Element:
    def __init__(self, path, bounds, visible):
        self.path, self.bounds, self.visible = path, bounds, visible
        self.name = path[-1]

    @property
    def shown(self):
        return self.visible[2] > .5 and self.visible[3] > .5

    def at(self, x=.5, y=.5):
        left, top, width, height = self.visible
        return left + width * x, top + height * y

    def __repr__(self):
        return f"<{'/'.join(self.path)} {self.bounds}>"


class Recorder(threading.Thread):
    """Composes every open window and the overlay into one AV1 video, as if the
    windows were on one desktop. Uses its own connection to the app."""
    def __init__(self, test, path):
        super().__init__(daemon=True)
        self.test, self.path, self.stopping, self.error = test, path, threading.Event(), None
        self.started = None

    def run(self):
        try:
            link, encoder, frames, live = self.test.connect(), None, 0, 0.
            self.started = started = time.monotonic()
            while not self.stopping.is_set():
                try:
                    frame = self.test.frame(link)
                except (RuntimeError, OSError, ValueError):
                    break  # The case closed the app, maybe halfway through a picture.
                frame = self.test.overlay.draw(frame)
                if encoder is None:
                    size = tuple(n // 2 * 2 for n in frame.size)
                    encoder = subprocess.Popen(
                        [check_encoder(), "-y", "-v", "error", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", "%dx%d" % size,
                         "-r", str(FPS), "-i", "-", *encoder_args(), str(self.path)], stdin=subprocess.PIPE,
                        stderr=(self.path.parent / "ffmpeg.log").open("w"))
                picture = frame.convert("RGB").crop((0, 0, *size))
                if time.monotonic() - live > .7:  # For the report's "Running now".
                    live, small = time.monotonic(), self.path.parent / "live.tmp"
                    picture.resize((size[0] // 2, size[1] // 2)).save(small, "JPEG", quality=70)
                    small.replace(small.with_name("live.jpg"))
                data = picture.tobytes()
                # Repeat a frame that took long, so the video keeps real time.
                due = max(1, round((time.monotonic() - started) * FPS) - frames)
                for _ in range(due):
                    encoder.stdin.write(data)
                frames += due
                self.stopping.wait(max(0, started + frames / FPS - time.monotonic()))
            if encoder:
                encoder.stdin.close()
                if encoder.wait(30):
                    raise RuntimeError(f"FFmpeg exited with code {encoder.returncode}")
        except Exception as error:  # noqa: BLE001 - reported with the case
            self.error = error
        finally:
            (self.path.parent / "live.jpg").unlink(missing_ok=True)

    def stop(self):
        self.stopping.set()
        self.join(40)


def image(reply):
    return Image.frombytes("RGBA", (reply["width"], reply["height"]), reply["binary"])


def compose(link, shrink=1):
    """Every shown window on one canvas, the size of the largest one.
    Among windows of that size the one in front hides the others."""
    windows = [w for w in link.ask("windows")["windows"] if w["shown"]]
    if not windows:
        raise RuntimeError("no window is open")
    base = max(windows, key=lambda w: w["bounds"][2] * w["bounds"][3])  # The first is in front.
    canvas = image(link.ask("capture", window=base["id"], shrink=shrink))
    scale = canvas.width / base["bounds"][2]
    result = Image.new("RGBA", canvas.size, (0, 0, 0, 255))
    result.alpha_composite(canvas)
    for window in reversed(windows):
        if window["bounds"][2:] == base["bounds"][2:]:
            continue
        picture = image(link.ask("capture", window=window["id"], shrink=shrink))
        x, y = ((window["bounds"][i] - base["bounds"][i]) * scale for i in (0, 1))
        x = max(0, min(int(x), canvas.width - picture.width))
        y = max(0, min(int(y), canvas.height - picture.height))
        result.alpha_composite(picture.crop((0, 0, canvas.width - x, canvas.height - y)), (x, y))
    return result


def free_port():
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        return probe.getsockname()[1]


class Test:
    listen = None  # The private server's remote address, if it starts with one.

    def __init__(self, name, folder, video=True, client="", server_config=None, args=(), shell=None if os.name == "nt" else "/bin/sh",
                 macos_control_click=False):
        self.name, self.folder, self.video = name, Path(folder), video
        self.macos_control_click = macos_control_click
        self.folder.mkdir(parents=True, exist_ok=True)
        self.client, self.server_config, self.args, self.shell = client, server_config, args, shell
        self.checks, self.shots, self.allowed, self.steps = [], [], [], []
        self.events = []  # [video second, True/False or None for a step, text], in order.
        self.overlay, self.window, self.held, self.mods = Overlay(), None, None, []
        self.process = self.recorder = self.server = self.pane_env = None

    # --- setup ------------------------------------------------------------

    def __enter__(self):
        for binary in (APP, GFT):
            if not binary.is_file():
                raise RuntimeError(f"{binary} is missing: run `mise run gpui:e2e:build`")
        # Socket paths are limited to 104 bytes, so the private home is short.
        self.home = Path(tempfile.mkdtemp(prefix="gft-gpui-", dir=None if WINDOWS else "/tmp")).resolve()
        self.socket = self.home / "app.sock"
        self.env = {k: v for k, v in os.environ.items()
                    if not k.startswith(("GFT_", "GRAFFITTY_", "DYLD_", "CODEX_", "CLAUDE"))}
        self.env.update(HOME=str(self.home / "home"), PS1="$ ", TERM="xterm-256color", GRAFFITTY_BIN=str(GFT))
        self.env["GRAFFITTY_CHROMIUM_HOST"] = str(CHROMIUM)
        (self.home / "home").mkdir()
        # The system profile puts the computer's name in the prompt.
        (self.home / "home/.profile").write_text("PS1='$ '\n")
        if WINDOWS:
            self.windows_home()
        for kind in ("CONFIG", "STATE", "DATA", "CACHE"):
            self.env[f"XDG_{kind}_HOME"] = str(self.home / kind.lower())
        config = self.home / "config/graffitty"
        config.mkdir(parents=True)
        (config / "client.toml").write_text('language = "en-US"\n' + self.client)
        if WINDOWS and not self.server_config:  # Without the person's profile.
            self.server_config = '[terminal]\nshell = ["pwsh.exe", "-NoLogo", "-NoProfile"]\n'
        if self.server_config:
            (config / "server.toml").write_text(self.server_config)
        os.environ["GRAFFITTY_TEST_SERVER"] = str(GFT)
        try:
            self.server = PrivateServer(self.env, self.home / "s", self.shell, listen=self.listen).__enter__()
            self.launch()
        except BaseException:
            self.close()
            raise
        return self

    def windows_home(self):
        """The rest of a private home on Windows, without the person's logins."""
        home = self.home / "home"
        folders = {"APPDATA": home / "AppData/Roaming", "LOCALAPPDATA": home / "AppData/Local", "TEMP": self.home / "tmp", "TMP": self.home / "tmp"}
        for folder in folders.values():
            folder.mkdir(parents=True, exist_ok=True)
        self.env = {k: v for k, v in self.env.items()
                    if not k.upper().startswith("SSH_") and not any(word in k.upper() for word in ("TOKEN", "SECRET", "PASSWORD", "API_KEY"))}
        self.env.update({k: str(v) for k, v in folders.items()}, USERPROFILE=str(home), POWERSHELL_UPDATECHECK="Off")

    def launch(self, *args):
        """Start the app and wait for its first terminal, or for the notice that
        the server could not start one."""
        self.log = (self.folder / "app.log").open("a")
        self.start_app(*args)
        self.link = self.wait(self._connect, "The app opens its test connection", 40, quiet=True)
        self.wait(lambda: self.state()["ready"] or self.has("empty-session-dialog"), "The first terminal is ready", 40, quiet=True)
        self.settle()
        if self.video:
            self.recorder = Recorder(self, self.folder / "video.mp4")
            self.recorder.start()

    def start_app(self, *args):
        self.socket.unlink(missing_ok=True)
        self.process = subprocess.Popen(
            [str(APP), f"--e2e-socket={self.socket}", "--workspace=main", *self.args, *args],
            env=self.env, cwd=self.home / "home", stdin=subprocess.DEVNULL, stdout=self.log, stderr=self.log)

    def connect(self):
        return Link(self.socket)

    def frame(self, link):
        """One picture for the recording."""
        return compose(link, 2)

    def relaunch(self, client=None, video=False):
        """Restart the app, with other client settings if given. The server and
        its shells live on. The video ends here, or starts over with `video`."""
        if self.recorder:
            self.recorder.stop()
        self.process.terminate()
        self.process.wait(10)
        self.log.close()
        if client is not None:
            (self.home / "config/graffitty/client.toml").write_text('language = "en-US"\n' + client)
        self.window, self.video = None, self.video and video
        self.launch()

    def _connect(self):
        if self.process.poll() is not None:
            raise Failed(f"The app exited with code {self.process.returncode}: {self.tail()}")
        try:
            return self.connect()
        except OSError:
            return None

    def tail(self):
        return " | ".join((self.folder / "app.log").read_text(errors="replace").splitlines()[-4:])

    def __exit__(self, kind, error, trace):
        try:
            if kind is None or issubclass(kind, Exception):
                self.finish(error)
        finally:
            self.close()
        return kind is not None and issubclass(kind, Exception)

    def finish(self, error):
        if error is not None and not (isinstance(error, Failed) and self.checks and not self.checks[-1][0]):
            self.check(False, f"{type(error).__name__}: {error}")
        if self.process and self.process.poll() is None:
            try:
                for message in self.messages():
                    if not any(part in message["text"] for part in self.allowed):
                        self.check(False, f"Unexpected app message: {message['text']}")
                self.check_guard()
                self.shot("end" if self.passed else "failure")
            except (RuntimeError, OSError) as closed:
                self.check(False, f"The app stopped responding: {closed} {self.tail()}")
        elif self.process and self.process.returncode:
            self.check(False, f"The app exited with code {self.process.returncode}: {self.tail()}")
        self.overlay.result = self.passed
        if self.recorder:
            time.sleep(1)
            self.recorder.stop()
            if self.recorder.error:
                self.check(False, f"Recording failed: {self.recorder.error!r}")

    def messages(self):
        return self.state()["messages"]

    def check_guard(self):
        guard = self.link.ask("guard")
        self.check(guard["onscreen"] == 0, "No window reached the screen")
        self.blocked = guard["blocked"]

    def close(self):
        if self.recorder:
            self.recorder.stop()
        if self.process:
            if self.process.poll() is None:
                self.process.terminate()
                try:
                    self.process.wait(10)
                except subprocess.TimeoutExpired:
                    self.process.kill()
                    self.process.wait(5)
            self.log.close()
        if self.server:
            log = self.server.directory / "server.log"
            if log.exists():
                shutil.copyfile(log, self.folder / "server.log")
            self.server.__exit__(None, None, None)
        shutil.rmtree(self.home, ignore_errors=True)

    # --- checks -----------------------------------------------------------

    @property
    def passed(self):
        return bool(self.checks) and all(ok for ok, _ in self.checks)

    def say(self, step):
        self.overlay.step = step
        self.note(None, step)
        self.steps.append(step)
        print(f"  · {step}", flush=True)

    def note(self, ok, text):
        started = getattr(self.recorder, "started", None)
        self.events.append((round(time.monotonic() - started, 1) if started else None, ok, text))

    def check(self, ok, message):
        ok = bool(ok)
        self.note(ok, message)
        self.checks.append((ok, message))
        self.overlay.toast(ok, message)
        print(f"  {'✓' if ok else '✗'} {message}", flush=True)
        return ok

    def need(self, ok, message):
        """A check the rest of the case depends on."""
        if not self.check(ok, message):
            raise Failed(message)

    def wait(self, ready, message, seconds=10., quiet=False):
        """Wait until `ready()` is true, and check that it came true."""
        deadline = time.monotonic() + seconds
        while True:
            value = ready()
            if value:
                if not quiet:
                    self.check(True, message)
                return value
            if time.monotonic() > deadline:
                self.check(False, f"{message} (waited {seconds:g} s)")
                raise Failed(message)
            time.sleep(.03)

    def soon(self, ready, message, seconds=3.):
        """`check` that `ready()` comes true; the case goes on either way."""
        deadline = time.monotonic() + seconds
        while not (value := ready()) and time.monotonic() < deadline:
            time.sleep(.03)
        self.check(value, message)
        return value

    def allow_message(self, part):
        self.allowed.append(part)

    # --- what the app shows -----------------------------------------------

    def ask(self, do, **params):
        if self.window is not None:
            params.setdefault("window", self.window)
        return self.link.ask(do, **params)

    def state(self):
        return self.ask("state")

    def windows(self):
        return self.link.ask("windows")["windows"]

    def text(self, pane=None, scrollback=False):
        return self.ask("text", pane=pane or self.state()["pane"], scrollback=scrollback)["text"]

    def elements(self, name=None):
        """Painted elements, back to front. `name` matches the end of an
        element's path: `close-tab-3` or `tab-strip/new`."""
        found = [Element(*entry) for entry in self.ask("elements")["elements"]]
        if name is None:
            return found
        want = name.split("/")
        def matches(path):
            rest = iter(reversed(path))
            return path[-1] == want[-1] and all(part in rest for part in reversed(want))
        return [e for e in found if matches(e.path) and e.shown]

    def find(self, name):
        found = self.elements(name)
        if not found:
            self.need(False, f"{name} is on screen")
        return found[-1]

    def button(self, surface, key):
        """A button a script draws, such as `split_right` in `pane-header-1`
        or a row of `script-panel-1`. The pointer must be over a pane header
        for its buttons to exist."""
        area, hits = self.find(surface), self.state()["hits"]
        if surface in hits["headers"]:
            listed, zoom = hits["headers"][surface], area.bounds[3] / 30
        else:
            listed, zoom = hits["panels"][surface]["hits"], hits["panels"][surface]["zoom"]
        for name, (x, y, w, h) in listed:
            if name == key and w and h:
                box = [area.bounds[0] + x * zoom, area.bounds[1] + y * zoom, w * zoom, h * zoom]
                return Element([*area.path, key], box, box)
        self.need(False, f"{surface} shows {key} (it has {', '.join(n for n, _ in listed)})")

    def header(self, pane, key):
        """Move onto a pane's header, then click one of its buttons."""
        self.click(self.header_button(pane, key))

    def header_button(self, pane, key):
        """Move onto a pane's header until this button is painted. The script's own
        list keeps the places from the last time the pointer was there."""
        self.move(self.find(f"pane-header-{pane}").at(.6, .5))
        self.wait(lambda: self.has(f"pane-header-{pane}-{key}"), f"The header of t{pane} shows {key}", 3, quiet=True)
        return self.find(f"pane-header-{pane}-{key}")

    # --- tabs -------------------------------------------------------------

    def order(self):
        return self.state()["layout"]["order"]

    def titles(self):
        state = self.state()
        return [state["titles"].get(str(tab), "") for tab in state["layout"]["order"]]

    def tab_panes(self, tab=None):
        """The panes of a tab, first placed first."""
        state = self.state()
        windows = state["layout"]["layout"]["tabs"][str(tab or state["tab"])]["windows"]
        return [number(w["key"]) for w in windows]

    def pid(self, pane):
        return self.state()["metadata"][str(pane)]["pid"]

    def select_tab(self, index):
        tab = self.order()[index]
        self.click(self.find(f"tab-{tab}").at(.3, .5))
        self.wait(lambda: self.state()["tab"] == tab, f"Tab {index + 1} is selected", quiet=True)
        self.settle()

    def open_tabs(self, count):
        """Setup: open tabs until there are `count`."""
        while len(self.order()) < count:
            before = len(self.order())
            self.action("NewTab")
            self.wait(lambda: len(self.order()) > before and self.state()["ready"], "A new tab opens", quiet=True)
        self.settle()

    def labelled_tabs(self, *names):
        """Setup: one tab per name, renamed as `gft pane rename` does."""
        self.say(f"Setup: {len(names)} tabs named {', '.join(names)}")
        self.open_tabs(len(names))
        self.shells = {}
        for tab, name in zip(self.order(), names):
            pane = self.tab_panes(tab)[0]
            if self.state()["tab"] != tab:
                self.select_tab(self.order().index(tab))
            # A shell may only rename its own pane.
            self.type(f'"$GRAFFITTY_BIN" pane rename {name}; clear', enter=True)
            self.shells[pane] = self.pid(pane)
        self.wait(lambda: self.titles() == list(names), f"The bar reads {', '.join(names)}")
        if self.state()["tab"] != self.order()[0]:
            self.select_tab(0)

    def same_shells(self):
        now = self.state()["metadata"]
        self.check(all(now.get(str(p), {}).get("pid") == pid for p, pid in self.shells.items()),
                   "Every shell is the same process as before")

    def has(self, name):
        return bool(self.elements(name))

    @contextmanager
    def slow_motion(self, factor=5):
        """Tab switches, session flights, fits and camera glides run `factor` times
        slower, so a busy Mac still draws enough of them to judge. Scrolling,
        typing and terminals keep real time."""
        self.ask("clock", speed=1 / factor)
        try:
            yield factor
        finally:
            self.ask("clock", speed=1)

    def settle(self, seconds=10.):
        """Wait until nothing moves: no animation and the same layout for a moment."""
        deadline, last, since = time.monotonic() + seconds, None, time.monotonic()
        while time.monotonic() < deadline:
            state = self.state()
            painted = [(e.path, e.bounds) for e in self.elements() if e.name.startswith(("pane", "tab"))]
            now = (state["view"], state["rects"], state["tab"], state["pane"], state["panes"], state["area"], painted)
            if now != last or state["moving"]:
                last, since = now, time.monotonic()
            elif time.monotonic() - since > .25:
                return state
            time.sleep(.03)
        self.need(False, f"The view comes to rest within {seconds:g} s")

    def still(self, box, seconds=10.):
        """Settle, then wait until `box` stops changing too: sparks outlive the
        layout's motion. Returns that picture."""
        self.settle(seconds)
        last, deadline = self.capture(), time.monotonic() + seconds
        while time.monotonic() < deadline:
            time.sleep(.3)
            before, last = last, self.capture()
            if self.changed(before, box, last) == 0:
                return last
        self.need(False, f"The picture comes to rest within {seconds:g} s")

    def shot(self, name):
        """Save every window at full resolution; returns the picture."""
        picture = self.picture()
        picture.convert("RGB").save(self.folder / f"{name}.png")
        self.shots.append(f"{name}.png")
        return picture

    def picture(self):
        return compose(self.link)

    def capture(self, **params):
        return image(self.ask("capture", **params))

    def bar(self):
        """Where the tab bar ends, or 0 without one. The view's y counts from there, also with a dock along the top."""
        strip = self.elements("tab-strip")
        return strip[0].bounds[1] + strip[0].bounds[3] if strip else 0

    def on_sheet(self, x, y):
        """Where a layout point, as in `state()["rects"]`, is in the window."""
        state = self.state()
        view, area = state["view"], state["area"]
        return view["x"] + (x - area[0]) * view["scale"], self.bar() + view["y"] + (y - area[1]) * view["scale"]

    def outlined(self, picture, rect, color):
        """The share of a layout rectangle's edge drawn in `color`."""
        (x, y), (right, bottom) = self.on_sheet(*rect[:2]), self.on_sheet(rect[0] + rect[2], rect[1] + rect[3])
        scale, picture = picture.width / self.state()["size"][0], picture.convert("RGB")
        edge = [(x + (right - x) * i / 60, end) for i in range(3, 58) for end in (y, bottom)]
        edge += [(end, y + (bottom - y) * i / 60) for i in range(3, 58) for end in (x, right)]
        def drawn(at):
            px, py = (int(n * scale) for n in at)
            near = [(px + i, py + j) for i in range(-4, 5) for j in range(-4, 5)]
            return any(0 <= a < picture.width and 0 <= b < picture.height
                       and max(abs(p - q) for p, q in zip(picture.getpixel((a, b)), color)) < 30 for a, b in near)
        return sum(map(drawn, edge)) / len(edge)

    def pixels(self, picture, box):
        """The part of a `capture()` inside `box`, in window points."""
        scale = picture.width / self.state()["size"][0]
        x, y, w, h = box
        return picture.crop([round(n * scale) for n in (x, y, x + w, y + h)]).convert("RGB")

    def changed(self, before, box, after=None, by=12):
        """The share of `box` that looks different from the picture `before`."""
        after = after or self.capture()
        gap = ImageChops.difference(self.pixels(before, box), self.pixels(after, box))
        gap = ImageChops.lighter(ImageChops.lighter(*gap.split()[:2]), gap.split()[2])
        return sum(gap.histogram()[by:]) / max(1, gap.width * gap.height)

    # --- the pointer ------------------------------------------------------

    def _point(self, target, y=None):
        if y is not None:
            return target, y
        if isinstance(target, str):
            target = self.find(target)
        return target.at() if isinstance(target, Element) else target

    def _show(self, x, y):
        self.at = (x, y)
        origin = [0, 0]
        if self.window is not None and self.recorder:
            windows = self.windows()
            base = max(windows, key=lambda w: w["bounds"][2] * w["bounds"][3])
            mine = next((w for w in windows if w["id"] == self.window), base)
            origin = [mine["bounds"][i] - base["bounds"][i] for i in (0, 1)]
        self.overlay.pointer = (x + origin[0], y + origin[1])

    def send(self, *events):
        for event in events:
            if self.mods:
                event.setdefault("mods", self.mods)
            if self.macos_control_click and event["type"] in ("down", "move", "up"):
                event["macos_control_click"] = True
        self.ask("input", events=list(events))

    at = (640, 400)

    def move(self, target, y=None, seconds=.12):
        """Glide the pointer, holding whatever button is down."""
        x, y = self._point(target, y)
        (from_x, from_y), started = self.at, time.monotonic()
        steps = max(3, min(30, int(math.dist(self.at, (x, y)) / 25), int(seconds * 60)))
        for i in range(1, steps + 1):
            part = i / steps
            part = part * part * (3 - 2 * part)
            here = (from_x + (x - from_x) * part, from_y + (y - from_y) * part)
            self._show(*here)
            event = {"type": "move", "x": here[0], "y": here[1]}
            if self.held:
                event["button"] = self.held
            self.send(event)
            time.sleep(max(0, started + seconds * i / steps - time.monotonic()))

    def press(self, button="left", clicks=1):
        self.held = self.overlay.pressed = button
        self.send({"type": "down", "x": self.at[0], "y": self.at[1], "button": button, "clicks": clicks})

    def release(self, clicks=1):
        button, self.held, self.overlay.pressed = self.held, None, False
        self.overlay.ripple(self.overlay.pointer)
        self.send({"type": "up", "x": self.at[0], "y": self.at[1], "button": button, "clicks": clicks})

    def click(self, target, y=None, button="left", clicks=1):
        self.move(target, y)
        for n in range(1, clicks + 1):
            self.press(button, n)
            time.sleep(.04)
            self.release(n)

    def double_click(self, target, y=None):
        self.click(target, y, clicks=2)

    def drag(self, start, end, seconds=.5, button="left"):
        self.move(start)
        self.press(button)
        self.move(end, seconds=seconds)
        self.release()

    def scroll(self, dy, dx=0, steps=10, mods=(), lines=False):
        """A trackpad scroll under the pointer; `lines` is a mouse wheel."""
        x, y = self.at
        event = dict(type="scroll", x=x, y=y, mods=list(mods))
        if lines:
            return self.send(dict(event, dx=dx, dy=dy, lines=True, phase="wheel"))
        self.send(dict(event, dx=0, dy=0, phase="started"))
        for _ in range(steps):
            self.send(dict(event, dx=dx / steps, dy=dy / steps, phase="moved"))
            time.sleep(1 / 60)
        self.send(dict(event, dx=0, dy=0, phase="ended"))

    def drop_files(self, paths, target, y=None):
        """Drags files in from another app and drops them on `target`."""
        x, y = self._point(target, y)
        event = dict(type="files", x=x, y=y)
        self.send(dict(event, phase="enter", paths=[str(path) for path in paths]))
        time.sleep(.05)
        self.send(dict(event, phase="over"))
        time.sleep(.05)
        self.send(dict(event, phase="drop"))

    def pinch(self, factor, steps=16):
        """A trackpad pinch under the pointer: above 1 zooms in."""
        x, y = self.at
        self.overlay.key("pinch in" if factor > 1 else "pinch out")
        self.send(dict(type="pinch", x=x, y=y, delta=0, phase="started"))
        for _ in range(steps):
            self.send(dict(type="pinch", x=x, y=y, delta=factor ** (1 / steps) - 1, phase="moved"))
            time.sleep(1 / 60)
        self.send(dict(type="pinch", x=x, y=y, delta=0, phase="ended"))

    def pan(self, dx, dy, start=None):
        """Drag the view by `dx`, `dy` with the right button."""
        self.move(start or self.at)
        x, y = self.at
        self.press("right")
        self.move((x + dx, y + dy), seconds=.4)
        self.release()

    # --- fingers ----------------------------------------------------------

    def touch(self, phase, x, y, finger=1):
        self.at = (x, y)
        self.overlay.pointer, self.overlay.pressed = (x, y), phase in ("started", "moved")
        self.send(dict(type="touch", id=finger, phase=phase, x=x, y=y))

    def tap(self, target, y=None, hold=.05):
        """A finger tap; a longer `hold` is a long press."""
        x, y = self._point(target, y)
        self.touch("started", x, y)
        time.sleep(hold)
        self.touch("ended", x, y)
        self.overlay.ripple((x, y))

    def swipe(self, start, end, seconds=.4, hold=0.):
        """Drag one finger, after resting it for `hold` seconds."""
        (x, y), (to_x, to_y) = self._point(start), self._point(end)
        self.touch("started", x, y)
        time.sleep(hold)
        steps = max(4, int(seconds * 60))
        for i in range(1, steps + 1):
            self.touch("moved", x + (to_x - x) * i / steps, y + (to_y - y) * i / steps)
            time.sleep(seconds / steps)
        self.touch("ended", to_x, to_y)

    def spread(self, centre, before, after, seconds=.4):
        """Two fingers, `before` pixels apart, move until `after` pixels apart."""
        x, y = self._point(centre)
        steps = max(4, int(seconds * 60))
        for i in range(steps + 1):
            half = (before + (after - before) * i / steps) / 2
            for finger, side in ((1, -1), (2, 1)):
                self.touch("moved" if i else "started", x + side * half, y, finger)
            time.sleep(seconds / steps)
        for finger, side in ((1, -1), (2, 1)):
            self.touch("ended", x + side * after / 2, y, finger)

    # --- the keyboard -----------------------------------------------------

    def keys(self, combo):
        """A shortcut such as `cmd+t` or `ctrl+shift+tab`."""
        *mods, key = combo.split("+") if not combo.endswith("++") else [*combo[:-2].split("+"), "+"]
        self.overlay.key("".join(SYMBOLS[m] for m in mods) + (key.upper() if len(key) == 1 else key))
        event = {"type": "key", "key": key, "mods": mods}
        if len(key) == 1 and not {"cmd", "ctrl"} & set(mods):
            event["char"] = key.upper() if "shift" in mods else key
        self.send({"type": "mods", "mods": mods}, event, {"type": "mods", "mods": self.mods})

    def type(self, text, enter=False):
        self.overlay.key(text + (" ⏎" if enter else ""))
        events = []
        for char in text:
            key = {" ": "space", "\n": "enter"}.get(char, char.lower())
            events.append({"type": "key", "key": key, "mods": ["shift"] if char.isupper() else []})
            if char != "\n":
                events[-1]["char"] = char
        if enter:
            events.append({"type": "key", "key": "enter"})
        self.send(*events)

    def run(self, command, pane=None, expect=None, seconds=10.):
        """Type a shell command into the focused terminal and wait for output."""
        self.type(command, enter=True)
        if expect:
            pane = pane or self.state()["pane"]
            self.wait(lambda: expect in self.text(pane), f"The terminal shows {expect!r}", seconds)

    def type_into(self, pane, text):
        """Focus a pane by its title bar, then type a line."""
        if self.state()["pane"] != pane:
            # The pane typed in last stays enlarged for a moment, over its neighbours' titles.
            self.wait(lambda: self.state()["raised"] is None, "No pane covers another", 30, quiet=True)
            self.click(self.find(f"pane-header-{pane}").at(.3))
            self.wait(lambda: self.state()["pane"] == pane, f"t{pane} has the keyboard", quiet=True)
        self.type(text, enter=True)

    def action(self, name):
        """Run a bindable action, as its menu item does."""
        self.overlay.key(name)
        self.ask("action", action=name)

    def menu(self, title):
        """Run a menu entry by its title, such as `Floating Pane Physics`."""
        self.keys("ctrl+a")
        self.type(":" + title)
        rows = lambda: [row["title"] for row in self.state()["command"]["rows"]]
        self.wait(lambda: title in rows(), f"The command line lists {title}", quiet=True)
        while (row := rows().index(title)) and self.state()["command"]["selected"] != row:
            self.keys("down")
        self.keys("enter")
        self.wait(lambda: not self.state()["command"]["open"], f"{title} runs", quiet=True)

    def gft(self, *args):
        """The `gft` command line, as run inside the first terminal."""
        if self.pane_env is None:
            path = self.home / "pane-env"
            self.type(f"env > {path}.new; mv {path}.new {path}; clear" if not WINDOWS else
                      f"gci env: | % {{ $_.Name + '=' + $_.Value }} | Set-Content -Encoding utf8 '{path}.new'; mv '{path}.new' '{path}'; clear", enter=True)
            self.wait(path.is_file, "The shell lists its environment", quiet=True)
            lines = (line.split("=", 1) for line in path.read_text("utf-8-sig").splitlines() if "=" in line)
            self.pane_env = {**self.env, **{k: v for k, v in lines if k.startswith("GRAFFITTY_")}}
        done = subprocess.run([str(GFT), *args], env=self.pane_env, capture_output=True, text=True, timeout=20)
        if done.returncode:
            raise RuntimeError(f"gft {' '.join(args)}: {done.stderr.strip() or done.stdout.strip()}")
        return done.stdout

    def remote(self):
        """The server's remote listener, or None: its `url` and pairing `token`."""
        return json.loads(self.server.descriptor.read_text())["remote"]

    def guest(self, name, url, token):
        """Another copy of the app, with its own private home, signed in to a
        remote server. Use it in a `with`; its checks count for this case."""
        file = self.home / f"{name}.json"
        file.write_text(json.dumps({"url": url, "token": token}))
        guest = Test(f"{self.name}: {name}", self.folder / name, False, args=(f"--remote-connection={file}",))
        guest.checks, guest.allowed = self.checks, self.allowed
        return guest

    # --- arranging panes --------------------------------------------------

    def tab_layout(self, tab=None):
        """The saved layout of a tab: `enabled` (tiling), `physics`, `tiles`, `windows`."""
        state = self.state()
        return state["layout"]["layout"]["tabs"][str(tab or state["tab"])]

    def box(self, pane):
        """Where a pane is painted: left, top, width, height."""
        return self.find(f"pane-{pane}").bounds

    def rect(self, pane):
        """Where a pane is in the workspace, whatever the camera shows."""
        key = pane if isinstance(pane, str) else address(pane)
        return self.state()["rects"].get(key)

    def set_physics(self, on):
        """Setup: View > Floating Pane Physics, in this tab."""
        if self.tab_layout()["physics"] != on:
            self.menu("Floating Pane Physics")
            self.wait(lambda: self.tab_layout()["physics"] == on, f"Floating pane physics turns {'on' if on else 'off'}", quiet=True)

    def set_tiling(self, on):
        """Setup: tile or float the panes of this tab."""
        if self.tab_layout()["enabled"] != on:
            self.action("ToggleTiling")
            self.wait(lambda: self.tab_layout()["enabled"] == on, f"Tiling turns {'on' if on else 'off'}", quiet=True)

    @contextmanager
    def hold_load(self, source):
        """Delay terrain uploads, the first remote tab or every new layout while other windows still respond."""
        self.ask("hold-load", source=source, hold=True)
        try:
            yield
        finally:
            self.ask("hold-load", source=source, hold=False)

    def bistro_pack(self):
        """The unpacked Bistro world. The pack is not in this repository: it comes
        from GRAFFITTY_BISTRO_PACK or a `bistro-world` checkout beside this one."""
        packs = [os.environ.get("GRAFFITTY_BISTRO_PACK"),
                 *sorted((ROOT.parent / "bistro-world/release").glob("*/bistro-world.zip"), reverse=True)]
        pack = next((Path(p) for p in packs if p and Path(p).is_file()), None)
        self.need(pack, "The Bistro pack is available (or set GRAFFITTY_BISTRO_PACK)")
        stat = pack.stat()
        unpacked = ROOT / "build/gpui-e2e-worlds" / f"bistro-{stat.st_size}-{int(stat.st_mtime)}"
        if not unpacked.is_dir():
            unpacked.parent.mkdir(parents=True, exist_ok=True)
            fresh = Path(tempfile.mkdtemp(dir=unpacked.parent))
            shutil.unpack_archive(pack, fresh)
            os.replace(next(d for d in fresh.iterdir() if (d / "world.json").is_file()), unpacked)
            shutil.rmtree(fresh)
        return unpacked

    def open_bistro(self, *, wait=True):
        """Setup: install the Bistro world pack in the private home, and show it."""
        unpacked = self.bistro_pack()
        world = self.home / "data/graffitty/worlds/bevy/bistro"
        if not world.exists():
            world.parent.mkdir(parents=True, exist_ok=True)
            subprocess.run(["cp", "-cR", str(unpacked), str(world)], check=True)  # An APFS clone: no copying.
        self.show_bistro(wait=wait)

    def show_bistro(self, *, wait=True):
        self.menu("Bistro")
        self.wait(lambda: self.state()["world"] == "bistro" and self.state()["ready"], "Bistro opens", 60)
        if wait:
            self.wait_bistro()

    def wait_bistro(self):
        """Wait for Bistro's picture to settle after the initial load."""
        last, since = None, time.monotonic()
        def drawn():
            # The scene streams in: it is there once its picture has rested for two seconds.
            nonlocal last, since
            picture = self.capture(shrink=8, draw=True).convert("RGB")
            different = last and ImageChops.difference(last, picture).convert("L").point(lambda v: 255 * (v > 6)).histogram()[255]
            if last is None or different > 60:  # A blinking cursor is only a few.
                last, since = picture, time.monotonic()
            return time.monotonic() - since > 2 and len(set(picture.getdata())) > 1500
        self.wait(drawn, "Its scene is drawn", 60, quiet=True)
        self.settle(60)

    def set_world(self, path):
        """Setup: show this tab in `flat-2d` or `flat-3d`."""
        if self.state()["world"] != path:
            self.menu({"flat-2d": "Flat 2D", "flat-3d": "Flat 3D"}[path])
            self.wait(lambda: self.state()["world"] == path, f"The world is {path}", quiet=True)

    def place(self, pane, x, y, width, height):
        """Setup: put a floating pane at a workspace position."""
        want = [x, y, width, height]
        self.gft("pane", "place", "--target", address(pane), f"--at={x},{y}", "--size", f"{width}x{height}")
        self.wait(lambda: all(abs(a - b) < .5 for a, b in zip(self.rect(pane) or [1e9] * 4, want)),
                  f"{address(pane)} is placed", quiet=True)

    def follow(self, act, seconds=10.):
        """Run `act` and record the app's state until nothing moves. Returns the
        states and the longest time in which the view, once moving, was not
        repainted: on a busy Mac a glide may be too coarse to judge."""
        states, started = [self.state()], time.monotonic()
        act()
        changed, gap = time.monotonic(), 0.
        while True:
            states.append(self.state())
            now = time.monotonic()
            if states[-1]["view"] != states[-2]["view"]:
                gap, changed = max(gap, now - changed), now
            if not states[-1]["moving"] and now - changed > .3:
                return states, gap
            if now - started > seconds:
                self.need(False, f"The view comes to rest within {seconds:g} s")
            time.sleep(.004)

    def split(self, pane, button="split_right", click="left"):
        """Click a split icon in a pane's title bar; returns the new pane."""
        before = self.tab_panes()
        self.click(self.header_button(pane, button), button=click)
        self.wait(lambda: len(self.tab_panes()) == len(before) + 1, "A pane opens", quiet=True)
        self.settle()
        return next(p for p in self.tab_panes() if p not in before)

    def check_tiles(self, *panes):
        """Tiles stay inside Main View, do not overlap, and are painted where they belong."""
        state = self.state()
        left, top, width, height = state["area"]
        rects = {p: state["rects"][address(p)] for p in panes}
        inside = all(x >= left - .1 and y >= top - .1 and x + w <= left + width + .1 and y + h <= top + height + .1
                     for x, y, w, h in rects.values())
        apart = all(a[0] + a[2] <= b[0] + .1 or b[0] + b[2] <= a[0] + .1 or a[1] + a[3] <= b[1] + .1 or b[1] + b[3] <= a[1] + .1
                    for i, a in enumerate(rects.values()) for b in list(rects.values())[i + 1:])
        painted = all(abs(a - b) <= .6 for p, r in rects.items() for a, b in zip(self.box(p), r))
        self.check(inside and apart and painted, "Tiles fit Main View without overlap, and are painted there"
                   + ("" if inside and apart and painted else f" ({rects}, inside {inside}, apart {apart}, painted {painted})"))
