"""The scenes of the store screenshots, and how the app gets there.

Each scene starts from three connected computers and leaves the app where the
next one can start. `stage.phone` is an upright phone; otherwise the device is a
tablet on its side, which always shows its side list."""
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import threading
import time

from harness import Test
from stage import Computer, agent

FILES = {"type": "tool", "name": "Bash", "input": "ls", "output": "index.html  server.py  style.css  tests"}
TESTS = {"type": "tool", "name": "Bash", "input": "pytest -q", "output": "24 passed in 1.32s"}
BUSY = {"type": "tool", "name": "Bash", "input": "pytest -q", "output": "", "ms": 3_600_000}  # Still at work in the picture.

SITE = 8000  # The number in the terminal and in the address bar.
LARGER = 4  # Steps of text size.
SCENES = {}


def scene(function):
    SCENES[function.__name__] = function
    return function


class Quiet(SimpleHTTPRequestHandler):
    def log_message(self, *_):
        pass


class Site(ThreadingHTTPServer):
    """Captures of several devices at once each serve the same page on one port."""
    allow_reuse_port = True


class Stage:
    def __init__(self, t, container, phone, shoot):
        self.t, self.container, self.phone, self.shoot = t, container, phone, shoot
        self.computers, self.site, self.staffed, self.larger = [], None, False, False

    def __enter__(self):
        t = self.t
        page = partial(Quiet, directory=str(Path(__file__).with_name("site")))
        try:
            self.site = Site(("127.0.0.1", SITE), page)
        except OSError as error:
            raise SystemExit(f"Port {SITE} is taken by another program: {error}") from None
        threading.Thread(target=self.site.serve_forever, daemon=True).start()
        for index in range(3):
            computer = Computer(t, index, self.container.shell)
            self.computers.append(computer)
            self.reach(computer)
            t.link.ask("identity", url=computer.url, hostname=computer.name, platform=computer.system, username="demo", address=computer.address, usage=computer.usage)
            computer.start()
        for computer in self.computers:
            self.add(computer)
        return self

    def __exit__(self, *_):
        for computer in self.computers:
            computer.close()
        if self.site:
            self.site.shutdown()
            self.site.server_close()

    def reach(self, computer):
        """A phone reaches this computer's port over its cable."""
        if hasattr(self.t, "reach"):
            self.t.reach(computer.url)

    # --- steps --------------------------------------------------------------

    def tap(self, name):
        t = self.t
        t.wait(lambda: t.has(name), f"{name} is on screen", 20, quiet=True)
        t.tap(name)

    def reveal(self, name, inside):
        """Scroll a form that the keyboard covers until all of `name` shows."""
        t = self.t
        for _ in range(8):
            found = [e for e in t.elements() if e.name == name]
            if found and found[-1].visible[3] >= found[-1].bounds[3] - 1:
                return
            shown = [e.name for e in t.elements() if e.name.startswith("server-field-")]
            left, top, _, height = t.find(inside).visible
            above = found[-1].bounds[1] < top if found else bool(shown) and name < min(shown)
            here, there = (.4, .7) if above else (.7, .4)
            t.swipe((left + 6, top + height * here), (left + 6, top + height * there), hold=.05)
            last = None  # A tap on a form that still glides only stops it.
            while last != (last := [e.bounds for e in t.elements() if e.name.startswith("server-field-")]):
                time.sleep(.5)

    def add(self, computer):
        """Add a server in the app's own form, and wait for its workspace."""
        t = self.t
        t.say(f"Connect {computer.name}")
        self.servers()
        # An Android keyboard covers half of the form: its driver scrolls.
        if hasattr(t, "sign_in"):
            t.sign_in(computer.name, computer.url, computer.token)
            self.rest()
            return
        self.tap("add-server")
        t.wait(lambda: t.has("server-field-2"), "The form opens", 20, quiet=True)
        time.sleep(1.5)  # It slides in: a tap on a moving field is lost.
        for field, text in ((0, computer.name), (2, computer.url), (3, computer.token)):
            self.reveal(f"server-field-{field}", "server-form")
            self.tap(f"server-field-{field}")
            time.sleep(.2)
            t.keys("cmd+a")
            Test.type(t, text)
        self.tap("server-save")
        t.wait(lambda: not t.has("server-form"), "The form closes", 20, quiet=True)
        t.wait(lambda: sum(w["desktop"] for w in t.windows()) == computer.index + 1, f"{computer.name} connects", 20, quiet=True)
        time.sleep(1.5)
        if not self.workspace():  # The app may open a new server by itself.
            self.tap("home-start")
        t.wait(self.workspace, f"{computer.name} opens", 20, quiet=True)
        self.rest()

    def workspace(self):
        """Whether a workspace is in front and drawn, not the server list."""
        try:
            return not self.t.has("add-server") and self.t.state()["ready"]
        except RuntimeError:  # Its window is not there yet.
            return False

    def servers(self):
        """Go to the server list."""
        t = self.t
        if self.workspace():
            self.tap("back-to-servers") if t.has("back-to-servers") else t.leave()
        t.wait(lambda: t.has("add-server"), "The server list opens", 20, quiet=True)
        time.sleep(1.2)

    def open(self):
        """Go to the first computer's workspace."""
        if not self.workspace():
            self.tap("home-start")
            self.t.wait(self.workspace, "The workspace opens", 30, quiet=True)
            self.rest()
        if not self.t.state()["servers"][0]["sessions"][0]["viewing"]:
            self.pick(self.computers[0])
        if not self.staffed:
            self.staffed = True
            self.computers[0].gft("t1", "pane", "rename", "website")
            self.crew()
        if not self.phone:
            self.panel(300)

    def pick(self, computer):
        """Tap this computer's first session in the side list."""
        t = self.t
        panels = t.state()["hits"]["panels"]
        body = next(key for key, panel in panels.items() if panel["name"] == "sessions")
        left, top, *_ = t.find(body).bounds
        x, y, w, h = next(box for name, box in panels[body]["hits"] if name == f"session-{computer.url}-$1")
        zoom = panels[body]["zoom"]
        t.tap(left + (x + w / 2) * zoom, top + (y + h / 2) * zoom)
        t.wait(lambda: t.state()["servers"][computer.index]["sessions"][0]["viewing"], f"{computer.name} is in front", 30, quiet=True)
        self.rest()

    def crew(self):
        """An agent or two on every computer, each in a session of its own."""
        mac, pc, linux = self.computers
        for computer, name, *rest in (
                (mac, "Order page", "claude", "Add an order page", "The order page is ready.", [FILES, TESTS]),
                (mac, "Menu photos", "codex", "Resize the menu photos", "", [FILES, BUSY]),
                (pc, "Windows tests", "codex", "Test the website on Windows", "All 24 tests pass on Windows.", [TESTS]),
                (linux, "Deploy", "claude", "Deploy the website", "", [FILES, BUSY])):
            before = len(list(computer.home.glob("env-t*")))
            computer.start(name, agent(self.container, name, *rest))
            self.t.wait(lambda: len(list(computer.home.glob("env-t*"))) > before, f"{name} starts", 30, quiet=True)
        time.sleep(3)

    def tab(self, command=None):
        """A new tab; its terminal starts with `command`. Returns the pane."""
        t, computer = self.t, self.computers[0]
        before = t.state()["tab"]
        if command:
            computer.next(command)
        t.action("NewTab")
        t.wait(lambda: t.state()["tab"] != before and t.state()["pane"], "The tab opens", 20, quiet=True)
        self.rest()
        for action in ("IncreaseFontSize", "DecreaseFontSize"):  # The scripted agent draws again at the final width.
            t.action(action)
            time.sleep(.6)
        return f"t{t.state()['pane']}"

    def panel(self, width):
        """Drag the side list to this width."""
        t = self.t
        x, y = t.find("dock-sidebar-edge-0").at(.5, .45)
        if abs(x - width) > 12:
            t.swipe((x, y), (width, y), seconds=.5, hold=.1)
            self.rest()

    def team(self, *members):
        """Agents beside this tab's first one. Each is (name, provider, prompt,
        response, steps, column, row): columns and rows are around Main View."""
        t, computer = self.t, self.computers[0]
        first = f"t{t.state()['pane']}"
        if not self.larger:  # The whole graph is drawn small, so its letters are larger.
            self.larger = True
            for _ in range(LARGER):
                t.action("IncreaseFontSize")
                time.sleep(.6)
        x, y, w, h = t.state()["rects"][first]
        # Upright: two columns, above and below. On its side: a column on each side, and row 2 below.
        wide, high = (w, h * .56) if self.phone else (w * .62, (h - 60) / 2)
        made = []
        for name, provider, prompt, response, steps, column, row in members:
            if self.phone:
                left = x + w / 2 + (column - 1) * (wide + 60) + 30
                top = y + h + 110 + (row - 1) * (high + 130) if row > 0 else y - 110 - high + (row + 1) * (high + 130)
            else:
                left = x + w + 150 + (column - 1) * (wide + 120) if column > 0 else x - 150 - wide + (column + 1) * (wide + 120)
                top = y + row * (high + 60)
                if row == 2:  # Below Main View.
                    left, top = x + (w - wide) / 2, y + h + 150
            made.append(computer.run(first, name, agent(self.container, name, provider, prompt, response, steps),
                                     f"--at={left:.0f},{top:.0f}", f"--size={wide:.0f}x{high:.0f}"))
        return first, made

    def wire(self, source, target, *kinds):
        self.computers[0].gft(source, "graph", "connect", "--from", source, "--to", target, *kinds)

    def working(self, *panes):
        """Wait until these agents have started, and the others are done. A wire
        made earlier would deliver their first answers."""
        def there():
            nodes = json.loads(self.computers[0].gft("t1", "graph", "list"))["result"]["nodes"]
            status = {node["pane"]: node["status"] for node in nodes if node["provider"] in ("claude", "codex")}
            shown = [pane for pane in self.t.state()["rects"] if pane.startswith("t")]
            return all(status.get(pane) == ("busy" if pane in panes else "idle") for pane in shown)
        self.t.wait(there, "Every agent is ready", 40, quiet=True)
        time.sleep(1)

    def overview(self, name):
        """Take the picture with every pane in view."""
        time.sleep(2)
        self.t.action("FitToAllPanes")
        self.rest()
        self.shoot(name)

    def rest(self):
        """End the typing camera and wait for every motion."""
        self.t.action("SettleEffects")
        self.t.settle(40)
        time.sleep(.6)


@scene
def computers(s):
    """Connect your computers."""
    s.t.wait(lambda: all(server["fonts_ready"] for server in s.t.state()["servers"]), "Every computer's fonts arrive", 120, quiet=True)
    s.servers()
    s.shoot("computers")


@scene
def terminals(s):
    """Tiled terminals and Chromium."""
    website(s)
    s.shoot("terminals")


def website(s):
    """A terminal that serves a page, and Chromium that shows it."""
    s.open()
    mac = s.computers[0]
    mac.gft("t1", "chromium", "new", "--url", f"http://localhost:{SITE}", "--side", "below" if s.phone else "right")
    s.t.wait(lambda: "Sunrise" in json.dumps(s.t.state()), "The page opens", 30, quiet=True)
    time.sleep(3)  # Its picture.
    s.rest()
    # Now the terminal has its final width: a shell draws a line it is typing twice.
    mac.gft("t1", "terminal", "send-text", "--text", "ls", "--enter")
    time.sleep(1)
    mac.gft("t1", "terminal", "send-text", "--text", "python3 server.py", "--enter")
    time.sleep(1.5)
    s.rest()


@scene
def agents(s):
    """Agents over computers at a glance."""
    if not s.phone:  # A folding phone, open: its side list stays beside a terminal and the page.
        website(s)
    s.open()
    s.panel(300)
    s.shoot("agents")
    if s.phone:
        s.panel(48)


@scene
def terminal(s):
    """One agent on the whole screen."""
    s.open()
    pane = s.tab(agent(s.container, "Order page", "claude", "Add an order page",
                       "The order page is ready.\n\n- Pick a drink and a size\n- Pay on the page\n- Get an email when it is ready\n\nAll 24 tests pass. Want me to deploy it?", [FILES, TESTS]))
    time.sleep(2)
    s.shoot("terminal")
    s.t.action("CloseTab")
    s.t.wait(lambda: s.t.has("confirm-close"), "The app asks first", quiet=True)
    s.tap("confirm-close")
    s.t.wait(lambda: pane not in s.t.state()["rects"], "The tab closes", 20, quiet=True)
    s.rest()


@scene
def graph(s):
    """Agents that work together."""
    s.open()
    s.tab(agent(s.container, "Plan", "claude", "Plan an order page and hand it out", "Plan ready. Build has the page, Review checks it.", [FILES]))
    plan, (build, review) = s.team(
        ("Build", "codex", "Build the order page", "The order page works. All tests pass.", [FILES, TESTS], 0 if s.phone else 1, 1 if s.phone else 0),
        ("Review", "claude", "Review the order page", "Looks good. Ready to ship.", [FILES], 1, 1))
    s.working()
    s.wire(plan, build, "--send")
    s.wire(plan, review, "--send")
    s.wire(build, review, "--turn-completed")
    s.overview("graph")


@scene
def world(s):
    """A custom 3D world."""
    s.open()
    s.tab(agent(s.container, "Plan", "claude", "Open an online shop", "Five agents are on it.", [FILES]))
    rows = [("Shop page", "codex", "Build the shop page", "The shop page works.", [FILES, TESTS]),
            ("Payments", "codex", "Add payments", "Payments work in test mode.", [FILES, TESTS]),
            ("Photos", "codex", "Resize the photos", "", [FILES, BUSY]),
            ("Review", "claude", "Review every change", "Two small fixes sent back.", [FILES]),
            ("Release", "claude", "Release when all is approved", "", [BUSY])]
    spots = [(0, -1), (1, -1), (0, 1), (1, 1), (.5, 2)] if s.phone else [(-1, 0), (-1, 1), (1, 0), (1, 1), (0, 2)]
    plan, (page, pay, photos, review, release) = s.team(*((*row, *spot) for row, spot in zip(rows, spots)))
    s.working(photos, release)
    for target in (page, pay, photos):
        s.wire(plan, target, "--send")
    for source in (page, pay, photos):
        s.wire(source, review, "--turn-completed")
    s.wire(review, release, "--send")
    s.t.bistro()
    s.overview("world")
