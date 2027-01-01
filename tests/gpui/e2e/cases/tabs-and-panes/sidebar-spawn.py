"""Check the very first PTY size, before a program can redraw on SIGWINCH."""
import json
import runpy
import threading
import time
from contextlib import closing
from urllib.parse import urlsplit
from pathlib import Path

from harness import GFT

touch = runpy.run_path(str(Path(__file__).parents[1] / "android-simulated/_touch.py"))
SCRIPT = f"""
if ! test -f "$HOME/probe"; then exec /bin/sh; fi
stty size > "$HOME/grid-$$"
exec "{GFT}" dev node-mock claude --prompt x --think-ms 0 --char-ms 0
"""
SETUP = {"shell": None, "server_config": f"""[terminal]
shell_integration = false
shell = {json.dumps(["/bin/sh", "-c", SCRIPT])}
workspace_size = [392, 821]
{touch['remote_server']()}"""}


class GatedRelay(touch["Relay"]):
    """Pause only server replies, leaving requests free to overtake a resize."""

    def __init__(self, port):
        self.replies = threading.Event()
        self.replies.set()
        super().__init__(port)

    def carry(self, source, target):
        if source.getpeername() != self.target:
            return super().carry(source, target)
        try:
            while data := source.recv(65536):
                self.replies.wait(5)
                target.sendall(data)
        except OSError:
            pass


def play(t):
    home = t.home / "home"
    (home / "probe").touch()
    t.gft("session", "new", "-d", "-s", "detached")
    first = t.wait(lambda: next(home.glob("grid-*"), None), "The detached session records its grid")
    t.wait(lambda: first.read_text().strip(), "The first size arrives", quiet=True)
    t.check(first.read_text().strip() == "32 35", f"Detached session starts at its configured area ({first.read_text().strip()})")

    def opened(app, action, gate=None):
        previous = app.state()["pane"]
        app.action(action)
        if gate is not None:
            # Give an out-of-order child time to read its PTY before the final claim.
            time.sleep(.7)
            gate.set()
        pane = app.wait(lambda: (p := app.state()["pane"]) != previous and p, f"{action} focuses the new pane")
        app.wait(lambda: str(pane) in app.state()["panes"] and "for shortcut" in app.text(pane), "The mock draws its prompt", 20)
        state = app.settle()
        meta = state["metadata"][str(pane)]
        final = (meta["rows"], meta["columns"])
        initial = tuple(map(int, (home / f"grid-{app.pid(pane)}").read_text().split()))
        app.check(initial == final, f"{action} starts at its final grid ({initial} → {final})")
        app.check("─" * final[1] in app.text(pane), "The mock paints the entire prompt rule")

    def resize(app, edge, finger):
        start = app.find("dock-sidebar-edge-0").at()
        end = (edge + 4, start[1])
        if finger:
            touch["Finger"](app, start).to(end).lift()
        else:
            app.drag(start, end)
        app.settle()
        state = app.state()
        area = state["layout"]["tabs"][str(state["tab"])]["area"]
        app.need(area[0] == edge and area == state["area"], f"Server and view agree at {edge} points ({area})")

    with closing(GatedRelay(urlsplit(t.remote()["url"]).port)) as relay, \
            touch["phone"](t, f"ws://127.0.0.1:{relay.port}") as p:
        p.ask("resize", width=440, height=865)
        p.settle()
        time.sleep(3.2)  # Let the desktop's three-second Main View hold expire.
        p.tap(p.find(f"tab-{p.state()['tab']}").at(.3))
        p.wait(lambda: p.state()["area"][2] == 392, "The phone owns Main View")
        resize(p, 300, True)
        resize(p, 48, True)
        opened(p, "NewTab")
        opened(p, "NewTab")
        resize(p, 240, True)
        start = p.find("dock-sidebar-edge-0").at()
        relay.replies.clear()
        touch["Finger"](p, start).by(-4, 0, .08).to((52, start[1]), .12).lift()
        opened(p, "NewTab", relay.replies)
        p.shot("full-width")
        opened(p, "NewPaneBelow")
    resize(t, 300, False)
    resize(t, 48, False)
    opened(t, "NewTab")
    opened(t, "NewPaneRight")
