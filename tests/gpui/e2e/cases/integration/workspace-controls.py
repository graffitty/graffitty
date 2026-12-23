"""The Pane Status panel, files dropped on a pane, Overview and Fit, a refused
font in Messages and the log, and none of it typing in the terminal. Ported from
Windows replays: Windows itself and PowerShell's quotes are not covered. The
Chromium part needs its host app, which a clean checkout lacks."""
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from harness import address

from _fonts import Fonts, request
from _tty import Tty, clipboard

sys.path.append(str(Path(__file__).parents[1] / "agent-graph"))
from _graph import Graph  # noqa: E402

SETUP = {"client": '[effects]\nprofile = "off"\n'}
PAGE = (36, 82, 96)


class Status:
    """The Pane Status panel."""
    def __init__(self, t):
        self.t = t

    def panel(self):
        for name, panel in ((self.t.state()["hits"] or {}).get("panels") or {}).items():
            if panel["name"] == "pane-status" and self.t.has(name):
                return name, panel
        return None

    def tip(self, key):
        """What hovering a reading says."""
        found = self.panel()
        if not found or "tips" not in found[1]:
            return "missing tips"
        return found[1]["tips"].get(key, "")

    def measured(self):
        found = self.panel()
        return bool(found) and {"metric-cpu", "metric-memory", "metric-peak", "metric-processes"} <= {hit[0] for hit in found[1]["hits"]}

    def whole(self):
        """The readings must not end in "…": its dots are low, a last letter is tall."""
        name, panel = self.panel()
        left, top = self.t.find(name).bounds[:2]
        picture, cut = self.t.capture(draw=True), []
        for key, (x, y, w, h) in panel["hits"]:
            if not key.startswith("metric-") or "/" in key:
                continue
            crop = self.t.pixels(picture, (left + (x + 24) * panel["zoom"], top + y * panel["zoom"], (w - 24) * panel["zoom"], h * panel["zoom"]))
            ink = [(i % crop.width, i // crop.width) for i, p in enumerate(crop.getdata()) if min(p) > 150]
            rows, end = [y for _, y in ink], max(x for x, _ in ink)
            tail = [y for x, y in ink if x > end - 6]
            if max(tail) - min(tail) < (max(rows) - min(rows)) * .6:
                cut.append(key)
        self.t.check(not cut, f"Every reading is shown whole, in a panel with room ({', '.join(cut) or 'none'} cut)")

    def names(self, pid, who):
        self.t.soon(lambda: f"PID {pid}" in self.tip("metric-processes"), f"It names {who} ({self.tip('metric-processes')!r}, process {pid})", 8)


def monitor(t, pane):
    t.say("Open the Pane Status panel")
    status = Status(t)
    if not status.panel():
        t.action("PaneStatus")
    t.settle()
    t.click("dock-sidebar-edge-0", clicks=2)  # Widens the folded panels, which show less.
    t.wait(status.measured, "It shows CPU, memory, peak and processes", 20)
    t.settle()
    status.names(t.pid(pane), "the pane's shell")
    name = status.panel()[0]
    status.whole()
    t.shot("monitor")
    t.say("It follows the shell's use")
    quiet = t.capture()
    t.type("yes > /dev/null", enter=True)
    t.soon(lambda: t.changed(quiet, t.find(name).bounds) > .001, "The readings change while a program is busy", 10)
    t.shot("monitor-busy")
    t.keys("ctrl+c")
    t.say("Pinch over the panel, then over the workspace")
    t.settle()
    view = t.state()["view"]
    t.move(t.find(name))
    t.pinch(1.3)
    t.settle()
    t.check(t.state()["view"] == view, "Over the panel, the workspace does not zoom")
    x, y, w, h = t.state()["area"]
    t.move(x + w / 2, y + h / 2)
    t.pinch(1.3)
    t.settle()
    t.check(t.state()["view"]["scale"] > view["scale"] * 1.1, "Outside it, the workspace does")
    t.action("FitToMainView")
    t.settle()
    return status


def browser(t, graph, status, pane):
    t.say("Open a browser pane beside it")
    body = (f"<!doctype html><title>Resources</title><body style='background:rgb{PAGE};color:white'><h1>Chromium resource identity</h1>").encode()

    class Page(BaseHTTPRequestHandler):
        def do_GET(self):
            self.send_response(200)
            self.send_header("Content-Type", "text/html")
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *_):
            pass
    server = ThreadingHTTPServer(("127.0.0.1", 0), Page)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    reply = graph.rpc(pane, "chromium.create", {"url": f"http://127.0.0.1:{server.server_port}/"})
    if not t.check("result" in reply, "A real Chromium pane opens" + (f" (blocked: {reply['error']['message']})" if "error" in reply else "")):
        return None
    chromium = int(reply["result"]["pane"][1:]) + (1 << 32)
    t.wait(lambda: f"pane-header-{chromium}" in {e.name for e in t.elements()}, "Its pane shows", 20, quiet=True)
    t.settle()

    def painted():
        x, y, w, h = t.find(f"pane-{chromium}").visible
        data = t.pixels(t.capture(), (x + w * .3, y + h * .5, w * .4, h * .3)).getdata()
        return sum(max(abs(a - b) for a, b in zip(p, PAGE)) < 8 for p in data) > len(data) * .9
    t.wait(painted, "The page is painted", 30)
    command = graph.ask(pane, "chromium.command", {"chromium": address(chromium), "action": "chrome-state", "args": {}})
    answer = {}
    def ready():
        answer.update(graph.ask(pane, "chromium.result", {"chromium": address(chromium), "ticket": command["ticket"]}) or {})
        return "result" in answer
    t.wait(ready, "The browser answers", 15, quiet=True)
    pid = answer["result"].get("pid")
    t.click(t.find(f"pane-header-{chromium}").at(.3))
    t.wait(lambda: t.state()["pane"] == chromium, "The browser pane has the keyboard", quiet=True)
    t.check(pid and pid != t.pid(pane), "The browser is a process of its own")
    t.soon(status.measured, "Its use is measured", 20)
    status.names(pid, "the browser, not the shell")
    status.whole()
    t.shot("monitor-chromium")
    return chromium


def drops(t, tty, chromium):
    t.say("Drop two files on the terminal")
    folder = t.home / "dropped files"
    folder.mkdir()
    paths = [folder / "a'b 한글.txt", folder / "$(echo EXECUTED).txt"]
    for path in paths:
        path.write_text("fixture")
    tty.write("\x1b[?2004h\x1b[5;1HDROP_READY", "DROP_READY")
    here = lambda: t.find(f"terminal-surface-{tty.pane}")
    since = len(tty.received)
    with Fonts(t):
        t.drop_files(paths, here())
        tty.write("")
        t.check(tty.received[since:] == "", "While a dialog is open, nothing is typed")
    t.settle()
    t.drop_files(paths, here())
    quoted = " ".join("'" + str(path).replace("'", "'\\''") + "'" for path in paths)
    tty.got(f"\x1b[200~{quoted} \x1b[201~", "The program gets both quoted paths as one paste, with one space after", since)
    t.shot("dropped")
    if chromium:
        since = len(tty.received)
        t.click(t.find(f"pane-header-{chromium}").at(.3))
        t.wait(lambda: t.state()["pane"] == chromium, "The browser pane has the keyboard", quiet=True)
        t.drop_files([folder / "BROWSER_DROP_MUST_NOT_TYPE.txt"], t.find(f"pane-{chromium}"))
        time.sleep(.3)  # Time for a wrong paste to arrive.
        tty.write("")
        t.check(tty.received[since:] == "", "With the browser pane in use, a drop types nothing in the terminal")
        t.click(t.find(f"pane-header-{tty.pane}").at(.3))
        t.wait(lambda: t.state()["pane"] == tty.pane, "The terminal has the keyboard again", quiet=True)


def views(t, tty):
    t.say("Overview, then Fit to Main View twice")
    panes, since = set(t.state()["panes"]), len(tty.received)
    t.action("Overview")
    overview = t.settle()["view"]
    t.shot("workspace-overview")
    t.action("FitToMainView")
    fitted = t.settle()["view"]
    t.check(abs(fitted["scale"] - overview["scale"]) > .05, "Fit changes the view")
    t.shot("workspace-fit")
    t.action("FitToMainView")
    again = t.settle()["view"]
    t.check(all(abs(again[k] - overview[k]) < .01 for k in ("scale", "x", "y")), f"Fit again brings back the same Overview ({again}, {overview})")
    t.action("FitToMainView")
    t.settle()
    t.check(set(t.state()["panes"]) == panes, "The panes are the same")
    tty.write("")
    t.check(tty.received[since:] == "", "The menus type nothing in the terminal")


def refusal(t, tty):
    t.say("Give the Fonts dialog broken JSON, then a font that is not there")
    since = len(tty.received)
    with Fonts(t) as form:
        form.advanced()
        t.check(form.t.has("environment-lines") and t.find("environment-lines").visible[3] >= 200, "The complete JSON has a large editor")
        t.shot("font-advanced")
        form.write("{ bad JSON 한글")
        t.check(form.apply(), "Broken JSON is refused")
        t.shot("font-refused")
    missing = "/missing/글꼴-없는.ttf"
    t.allow_message(missing)
    message = request(t, paths=[missing])
    t.check(missing in (message or ""), f"The dialog names the missing font ({message})")
    t.wait(lambda: t.has("message-history"), "The Messages panel shows", quiet=True)
    t.settle()
    t.ask("clipboard", text="NOT_COPIED")
    t.click("message-history")
    t.keys("cmd+c")
    t.check(missing in clipboard(t), f"Its text can be copied ({clipboard(t)[:160]!r})")
    t.shot("messages-error")
    t.say("Open the log")
    known = {tuple(e.path) for e in t.elements()}
    t.click("open-log")
    t.wait(lambda: {tuple(e.path) for e in t.elements()} - known, "The log opens", quiet=True)
    t.settle()
    t.shot("messages-log")
    t.ask("clipboard", text="NOT_COPIED")
    t.keys("cmd+c")
    t.check(missing in clipboard(t), "The log has the refused font")
    width, height = t.state()["size"]
    new = [e for e in t.elements() if tuple(e.path) not in known]
    t.check(all(0 <= e.bounds[0] and e.bounds[0] + e.bounds[2] <= width + 1 for e in new), "It stays inside the window")
    t.keys("escape")
    t.settle()
    t.click("dismiss-messages")
    t.settle()
    tty.write("")
    t.check(tty.received[since:] == "", "None of this types in the terminal")


def play(t):
    pane = t.state()["pane"]
    graph, pid = Graph(t), t.pid(pane)
    graph.rpc(pane, "graph.list")  # The shell lists its environment for this first.
    status = monitor(t, pane)
    chromium = browser(t, graph, status, pane)
    t.action("PaneStatus")
    t.wait(lambda: not status.panel(), "The panel closes", quiet=True)
    t.click(t.find(f"pane-header-{pane}").at(.3))
    t.wait(lambda: t.state()["pane"] == pane, "The terminal has the keyboard", quiet=True)
    tty = Tty(t)
    drops(t, tty, chromium)
    views(t, tty)
    refusal(t, tty)
    t.check(t.pid(pane) == pid, "The shell is the same")
    tty.finish()
