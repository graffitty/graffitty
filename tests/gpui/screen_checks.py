"""Capture Godot and GPUI in the same 860x540 window, each on its own private server.

Writes one folder per app run under --evidence:

- `look`: the command line empty and with `ScrollPageUp` typed, then the
  scrollback at the bottom, after `ScrollPageUp`, after `ScrollTop`, and
  after `clear` (content fits). Compare the PNGs between the two apps.
- `run-N`: six command-line scroll commands, a capture after each, then
  typing to show the jump back to the bottom. Before every prefix key the
  runner waits until physical input has been idle for 2 s and logs it, so
  stray typing at the machine is visible in `steps.json`.

The apps run on a hidden test display (virtual_display.m) and never take
focus, so checks run while you keep working. GRAFFITTY_VISIBLE_CHECKS=1 puts
them on the main display instead, where AeroSpace would tile the window, so
the runner makes it floating first. Either way the window is placed at
(100, 100) on its display, and the pane must then be 76x18, or the run stops.

macOS only. Needs `godot` on PATH and release `gft` and `graffitty-gpui`.
Run with `--runs 5` for the 30-step scroll and prefix check.
"""
import argparse
import atexit
import hashlib
import json
import os
import re
import select
import shutil
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tests/support"))
from e2e_server import PrivateServer  # noqa: E402
from private_session_e2e import PrivateClient  # noqa: E402

AREA = [52, 42, 808, 462]
PANE = (76, 18)
COMMANDS = ["ScrollPageUp", "ScrollPageUp", "ScrollPageDown", "ScrollTop", "ScrollBottom", "ScrollTop"]


def idle_ms():
    out = subprocess.run(["ioreg", "-c", "IOHIDSystem", "-d", "4"], capture_output=True, text=True).stdout
    match = re.search(r'"HIDIdleTime" = (\d+)', out)
    return int(match.group(1)) / 1e6 if match else -1


def rect(text):
    x, y, w, h = map(float, re.findall(r"-?[\d.]+", text))
    return x, y, w, h


def placed_frame(reply):
    """The window's frame relative to its display: (100, 100, 860, 540) once placed."""
    screen, frame = rect(reply["screen"]), rect(reply["frame"])
    return frame[0] - screen[0], frame[1] - screen[1], frame[2], frame[3]


class HiddenDisplay:
    """A test display off the user's screens (virtual_display.m). It exists
    while this process holds the helper's stdin."""
    process = None
    id = None

    @classmethod
    def start(cls, evidence):
        """Use GRAFFITTY_SCREEN_DISPLAY's display when given: keeping one
        display for many runs avoids the blink macOS shows each time a
        display is added. Otherwise start one for this run."""
        if cls.process or cls.id or os.environ.get("GRAFFITTY_VISIBLE_CHECKS") == "1":
            return
        if os.environ.get("GRAFFITTY_SCREEN_DISPLAY"):
            cls.id = os.environ["GRAFFITTY_SCREEN_DISPLAY"]
            return
        helper = evidence / "virtual_display"
        subprocess.run(["xcrun", "clang", "-fobjc-arc", "-framework", "AppKit", "-framework", "CoreGraphics",
                        "-F/System/Library/PrivateFrameworks", "-framework", "SkyLight",
                        str(Path(__file__).with_name("virtual_display.m")), "-o", str(helper)], check=True)
        cls.process = subprocess.Popen([str(helper)], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        atexit.register(cls.stop)
        if not select.select([cls.process.stdout], [], [], 60)[0]:
            cls.stop()
            raise TimeoutError("WindowServer did not finish setting up the test display within 60 seconds")
        reply = cls.process.stdout.readline().split()
        if not reply or reply[0] == "0":
            cls.stop()
            raise RuntimeError("The hidden test display did not start; GRAFFITTY_VISIBLE_CHECKS=1 uses the main display")
        cls.id = reply[0]

    @classmethod
    def stop(cls):
        process = cls.process
        if process is None:
            return
        cls.process = cls.id = None
        process.stdin.close()
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            # Before initialization completes the helper cannot see stdin EOF.
            process.kill()
            process.wait(timeout=5)
        finally:
            process.stdout.close()


class App:
    def __init__(self, name, command, env, hook, folder, server):
        self.name, self.folder, self.server = name, folder, server
        self.dir = folder / "hook"
        self.dir.mkdir(parents=True)
        self.log = (folder / "app.log").open("w")
        env = dict(env, DYLD_INSERT_LIBRARIES=str(hook), GRAFFITTY_SCREEN_HOOK=str(self.dir))
        if HiddenDisplay.id:
            env["GRAFFITTY_SCREEN_DISPLAY"] = HiddenDisplay.id
        self.process = subprocess.Popen(command, env=env, stdout=self.log, stderr=self.log)

    def send(self, command, timeout=10.):
        reply = self.dir / "reply"
        reply.unlink(missing_ok=True)
        (self.dir / "next").write_text(command)
        (self.dir / "next").rename(self.dir / "request")
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            if reply.exists():
                return json.loads(reply.read_text())
            if self.process.poll() is not None:
                raise RuntimeError(f"{self.name} exited during {command}")
            time.sleep(.02)
        raise TimeoutError(command)

    def snap(self, tag):
        self.send("snap-" + tag)
        return self.dir / (tag + ".png")

    def place(self):
        """Place the window at 860x540 on its display and wait for the pane to follow."""
        window = self.send("start", timeout=30)["window"]
        aerospace = shutil.which("aerospace")
        # AeroSpace tiles windows on every display, the hidden one too. There
        # the window only floats: moving or focusing it would take the user's
        # screen and focus.
        commands = [["layout", "--window-id", str(window), "floating"]]
        if not HiddenDisplay.id:
            commands += [["move-node-to-monitor", "--window-id", str(window), "main"],
                         ["focus", "--window-id", str(window)]]
        for attempt in range(10):
            if aerospace:
                for args in commands:
                    subprocess.run([aerospace, *args], capture_output=True)
                time.sleep(.8)
            self.send("place")
            time.sleep(1.2)
            info = self.send("noop")
            # The main display's origin is (0, 0); the hidden one is elsewhere.
            on_display = (rect(info["screen"])[:2] != (0., 0.)) == bool(HiddenDisplay.id)
            placed = on_display and placed_frame(info) == (100., 100., 860., 540.)
            if placed and self.wait_pane():
                return dict(attempts=attempt + 1, **info)
        pane = self.server.topology()["panes"][0]
        raise RuntimeError(f"{self.name}: window {info} or pane {pane['columns']}x{pane['rows']} not {PANE}")

    def wait_pane(self, timeout=3.):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            pane = self.server.topology()["panes"][0]
            if (pane["columns"], pane["rows"]) == PANE:
                return True
            time.sleep(.2)
        return False

    def close(self):
        if self.process.poll() is None:
            self.process.terminate()
            self.process.wait(timeout=10)
        self.log.close()


class Server:
    def __init__(self, server):
        self.server = server

    def client(self):
        return PrivateClient(json.loads(self.server.descriptor.read_text())["local"], "$1")

    def topology(self):
        c = self.client()
        try:
            return c.topology
        finally:
            c.socket.close()

    def type(self, text):
        c = self.client()
        try:
            c.action("rpc", 1, method="pane.send", params=dict(target="t1", text=text, enter=True))
        finally:
            c.socket.close()

    def screen(self):
        c = self.client()
        try:
            return c.action("rpc", 1, method="session.capture", params={})["result"]["text"]
        finally:
            c.socket.close()

    def set_area(self):
        c = self.client()
        try:
            state = c.topology["workspace_state"]
            edit = dict(op="tab", tab=1, layout=state["layout"]["tabs"]["1"], settings=dict(area=AREA))
            c.action("workspace_edit", expected_revision=state["revision"], edit=edit)
        finally:
            c.socket.close()


def isolated_env(folder):
    env = {k: v for k, v in os.environ.items() if not k.startswith(("GFT_", "GRAFFITTY_", "DYLD_"))}
    env["HOME"] = str(folder / "home")
    env.update({f"XDG_{k}_HOME": str(folder / k.lower()) for k in ("CONFIG", "STATE", "DATA", "CACHE")})
    for path in (folder / "home", folder / "config/graffitty"):
        path.mkdir(parents=True, exist_ok=True)
    (folder / "config/graffitty/client.toml").write_text('language="en-US"\n[terminal]\ncopy_on_select="none"\n')
    return env


class Invalid(RuntimeError):
    """The run cannot be judged: rerun it."""


LIVE_LAYOUT = Path.home() / ".local/state/graffitty/list-docks.json"


def live_layout_hash():
    return hashlib.sha256(LIVE_LAYOUT.read_bytes()).hexdigest() if LIVE_LAYOUT.exists() else None


def session(name, command, hook, folder, steps):
    """Start a private server and the app, place the window, show `seq 1 200`, then run `steps`.

    Fails when the user's own panel layout file changes during the run."""
    before = live_layout_hash()
    try:
        return _session(name, command, hook, folder, steps)
    finally:
        if live_layout_hash() != before:
            raise RuntimeError(f"{LIVE_LAYOUT} changed during {folder}")


def _session(name, command, hook, folder, steps):
    env = isolated_env(folder)
    with PrivateServer(env, folder, "/bin/sh") as private:
        # A fresh private owner creates the named session on first attach.
        # Wait for its topology before measuring, even on a busy Mac.
        bootstrap = PrivateClient(json.loads(private.descriptor.read_text())["local"], "Alpha", timeout=30)
        bootstrap.socket.close()
        server = Server(private)
        server.set_area()
        app = App(name, command, env, hook, folder, server)
        try:
            time.sleep(2)
            placement = app.place()
            for attempt in range(1, 4):
                server.type('PS1="p> "; clear; seq 1 200')
                time.sleep(1)
                lines = [line for line in server.screen().splitlines() if line.strip()]
                if lines[-2:] == ["200", "p> "] or lines[-2:] == ["200", "p>"]:
                    break
            else:
                raise Invalid(f"{name}: shell setup not on screen: {lines[-3:]}")
            placement["setup_attempts"] = attempt
            app.send("click-250,200")
            time.sleep(1)
            return dict(placement=placement, **steps(app, server))
        finally:
            app.close()


def open_command_line(app):
    app.send("prefix")
    time.sleep(.35)
    app.send("colon")


def look(app, server):
    open_command_line(app)
    time.sleep(.6)
    app.snap("empty")
    app.send("text-ScrollPageUp")
    time.sleep(.5)
    app.snap("typed")
    app.send("escape")
    time.sleep(.6)
    app.snap("bottom")
    for name in ("ScrollPageUp", "ScrollTop"):
        open_command_line(app)
        time.sleep(.6)
        app.send("text-" + name)
        time.sleep(.4)
        app.send("enter")
        time.sleep(.8)
        app.snap(name)
    server.type("clear")
    time.sleep(1)
    app.snap("fits")
    return {}


def scroll_run(wait):
    def steps(app, server):
        log = []
        for n, name in enumerate(COMMANDS, 1):
            started = time.monotonic()
            while idle_ms() < 2000 and time.monotonic() - started < 120:
                time.sleep(.2)
            step = dict(n=n, name=name, idle_ms=round(idle_ms()), waited_ms=round((time.monotonic() - started) * 1000))
            app.send("prefix")
            time.sleep(.35)
            app.send("colon")
            time.sleep(wait)
            app.send("text-" + name)
            time.sleep(.35)
            app.snap(f"{n:02d}-search-{name}")
            step["idle_at_enter_ms"] = round(idle_ms())
            app.send("enter")
            time.sleep(.8)
            app.snap(f"{n:02d}-after-{name}")
            log.append(step)
        app.send("text-scroll-42")
        time.sleep(.8)
        app.snap("07-typed")
        return dict(steps=log)
    return steps


def prepare(evidence, godot, gpui):
    """Make the evidence folder, build the hook, and return it with each app's command."""
    os.environ.setdefault("GRAFFITTY_TEST_SERVER", str(ROOT / "target/release/gft"))
    evidence.mkdir(parents=True, exist_ok=False)
    HiddenDisplay.start(evidence)
    hook = evidence / "screen_hook.dylib"
    subprocess.run(["xcrun", "clang", "-dynamiclib", "-fobjc-arc", "-framework", "AppKit",
                    "-framework", "QuartzCore", "-framework", "Metal",
                    str(Path(__file__).with_name("screen_hook.m")), "-o", str(hook)], check=True)
    # The released Godot uses the hardened runtime, which drops DYLD_INSERT_LIBRARIES.
    # An ad hoc signed copy of the executable loads the hook.
    copy = evidence / "godot" / "Godot"
    copy.parent.mkdir()
    shutil.copy2(Path(shutil.which(godot) or godot).resolve(), copy)
    subprocess.run(["codesign", "--force", "--sign", "-", str(copy)], check=True, capture_output=True)
    return hook, dict(
        godot=[str(copy), "--path", str(ROOT / "frontends/godot/project"), "--", "--workspace=Alpha", "--no-plugin"],
        gpui=[str(gpui), "--workspace=Alpha"])


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--evidence", type=Path, required=True, help="New folder for captures and results")
    parser.add_argument("--gpui", type=Path, default=ROOT / "target/release/graffitty-gpui")
    parser.add_argument("--godot", default="godot", help="Godot executable; runs frontends/godot/project")
    parser.add_argument("--apps", default="godot,gpui")
    parser.add_argument("--runs", type=int, default=5, help="Scroll runs per app after the look run")
    parser.add_argument("--wait", type=float, default=.35, help="Seconds between ':' and the command text")
    args = parser.parse_args()
    evidence = args.evidence.resolve()
    hook, commands = prepare(evidence, args.godot, args.gpui)
    results = {}
    for name in args.apps.split(","):
        results[f"{name}/look"] = session(name, commands[name], hook, evidence / name / "look", look)
        for run in range(1, args.runs + 1):
            results[f"{name}/run-{run}"] = session(name, commands[name], hook, evidence / name / f"run-{run}",
                                                   scroll_run(args.wait))
        (evidence / "results.json").write_text(json.dumps(results, indent=1))
    print(evidence / "results.json")


if __name__ == "__main__":
    main()
