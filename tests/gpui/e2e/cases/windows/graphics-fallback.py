"""A graphics driver that crashes the app before its first picture: the app
starts again with the next one, says so, and remembers it.
The crash is made up. Not covered: a broken driver, and the Retry message
that comes when every driver fails."""
import json
import os
import signal
import subprocess
import time

from _windows import STILL, processes, server

SETUP = {"client": STILL, "shell": None, "server_config": server("pwsh.exe")}


def play(t):
    file = next((path for path in t.home.rglob("graphics.json")), None)
    t.need(file, "The app wrote down what it draws with")
    saved = lambda: json.loads(file.read_text())
    t.check(saved()["renderer"] == "direct3d" and saved()["proven"], "Direct3D drew the first picture")

    t.say("Start again with a Direct3D that crashes")
    file.unlink()
    t.process.terminate()
    t.process.wait(10)
    t.env["GRAFFITTY_E2E_GRAPHICS_CRASH"] = "direct3d"
    t.window = None
    old = t.process.pid
    t.start_app()
    crashed = t.process
    t.wait(lambda: crashed.poll() is not None, "The app dies", 30)
    def drawn():
        try:
            return saved()["proven"] and saved()
        except (OSError, ValueError):
            return None
    state = t.wait(drawn, "Another one draws in its place", 60)
    # A PC's own Vulkan or OpenGL may fail too, on a desktop without a screen.
    failed = [f["renderer"] for f in state["failures"]]
    order = ["direct3d", "vulkan", "opengl", "software"]
    t.check(failed and order[:len(failed) + 1] == [*failed, state["renderer"]], f"It uses the first one that works ({state['renderer']}, after {', '.join(failed)})")
    apps = lambda: [pid for pid, _, name in processes() if name == "graffitty-gpui.exe" and pid not in (old, crashed.pid)]
    t.process = Started(t.wait(lambda: len(apps()) == 1 and apps(), "Its watcher is gone", 20)[0])
    t.link = t.wait(lambda: connected(t), "It takes the case's requests", 40, quiet=True)
    t.allow_message("graphics")
    t.allow_message("rendering with the CPU")
    t.wait(lambda: t.state()["ready"], "Its terminal is ready", 40)
    t.settle()
    t.run("Write-Output ('NEXT=' + (6*7))", expect="NEXT=42")
    t.shot("next-driver")


class Started:
    """An app that the case did not start itself, in place of its `Popen`."""
    returncode = 0

    def __init__(self, pid):
        self.pid = pid

    def poll(self):
        return None if any(pid == self.pid for pid, _, _ in processes()) else 0

    def terminate(self):
        os.kill(self.pid, signal.SIGTERM)

    kill = terminate

    def wait(self, timeout):
        end = time.monotonic() + timeout
        while self.poll() is None:
            if time.monotonic() > end:
                raise subprocess.TimeoutExpired("graffitty-gpui", timeout)
            time.sleep(.1)


def connected(t):
    try:
        return t.connect()
    except OSError:
        return None
