"""Steps shared by the touch cases."""
import math
import socket
import sys
import threading
import time
from pathlib import Path

TOUCH = {"args": ["--touch-controls"]}
# The keys above the on-screen keyboard, left to right.
KEYS = ["copy", "paste", "escape", "tab", "ctrl", "alt", "shift", "left", "down", "up", "right",
        "home", "end", "pageup", "pagedown", "delete", "backspace"]
KEYBOARD, TEXT_SIZE, MICROPHONE = ("floating-control-0", "floating-control-1", "floating-control-2")


class Finger:
    """One finger that stays down between moves."""
    def __init__(self, t, at, number=1):
        self.t, self.at, self.number = t, t._point(at), number
        t.touch("started", *self.at, number)

    def to(self, target, seconds=.3):
        end, start = self.t._point(target), self.at
        steps = max(4, int(seconds * 60))
        for i in range(1, steps + 1):
            self.at = tuple(a + (b - a) * i / steps for a, b in zip(start, end))
            self.t.touch("moved", *self.at, self.number)
            time.sleep(seconds / steps)
        return self

    def by(self, dx, dy, seconds=.3):
        return self.to((self.at[0] + dx, self.at[1] + dy), seconds)

    def lift(self):
        self.t.touch("ended", *self.at, self.number)


def together(t, *moves):
    """Move several fingers in one report, as a touch screen does: (finger, dx, dy)."""
    for finger, dx, dy in moves:
        finger.at = finger.at[0] + dx, finger.at[1] + dy
    t.send(*(dict(type="touch", phase="moved", x=f.at[0], y=f.at[1], id=f.number) for f, _, _ in moves))


def double_tap(t, target):
    at = t._point(target)
    t.tap(at)
    time.sleep(.06)  # Between a person's two taps.
    t.tap(at)


def pan(t, dx, dy, centre=None, seconds=.4):
    """Two fingers, side by side, move the view."""
    x, y = centre or middle(t)
    fingers = [Finger(t, (x - 60, y), 1), Finger(t, (x + 60, y), 2)]
    time.sleep(.15)  # A third finger may still land before this.
    steps = max(4, int(seconds * 30))
    for _ in range(steps):
        together(t, *((finger, dx / steps, dy / steps) for finger in fingers))
        time.sleep(seconds / steps)
    for finger in fingers:
        finger.lift()


def middle(t):
    x, y, w, h = t.state()["area"]
    return x + w / 2, y + h / 2


def zoom(t, factor, centre=None):
    """Two fingers pinch by `factor`."""
    before = 300 if factor < 1 else 160
    t.spread(centre or middle(t), before, before * factor)
    return t.settle()


def still(t):
    """Wait until the last movement is drawn."""
    last, since, deadline = None, time.monotonic(), time.monotonic() + 4
    quiet = 1. if hasattr(t, "fingers") else .35  # A busy emulator can hold touches back.
    while time.monotonic() - since < quiet and time.monotonic() < deadline:
        now = t.state()["view"]
        if now != last:
            last, since = now, time.monotonic()
        time.sleep(.02)


def same_view(a, b):
    a, b = a["view"], b["view"]
    return a["tab"] == b["tab"] and abs(a["scale"] - b["scale"]) < .002 and abs(a["x"] - b["x"]) < 2 and abs(a["y"] - b["y"]) < 2


def view_text(state):
    v = state["view"]
    return f"{v['scale']:.3f} at {v['x']:.1f}, {v['y']:.1f}"


def command(t, name):
    """Run a menu command by its action name, on the command line."""
    t.keys("ctrl+a")
    t.type(":" + name)
    labels = lambda: [row["label"] for row in t.state()["command"]["rows"]]
    t.wait(lambda: labels()[:1] == [name], f"The command line finds {name}", quiet=True)
    t.keys("enter")
    t.wait(lambda: not t.state()["command"]["open"], f"{name} runs", quiet=True)


def calm(t):
    """End the typing effect. Its camera eases back over several seconds, on a
    busy emulator up to 30."""
    t.action("SettleEffects")
    return t.settle(60)


def tiling(t, on):
    t.set_tiling(on)
    t.settle()


def no_physics(t):
    """Floating panes stay where they are put, so exact places compare."""
    t.set_physics(False)
    calm(t)


def split(t, pane, button="split_right"):
    """Tap a split button in a pane's title bar; returns the new pane."""
    before = t.tab_panes()
    t.tap(f"pane-header-{pane}-{button}")
    t.wait(lambda: len(t.tab_panes()) == len(before) + 1, f"Tapping {button.replace('_', ' ')} opens one pane")
    t.settle()
    return next(p for p in t.tab_panes() if p not in before)


def beside(t):
    """The split that leaves both panes wide enough for their title buttons:
    on an upright phone, one above the other."""
    width, height = t.state()["area"][2:]
    return "split_right" if width > height else "split_down"


def new_tab(t):
    before = t.order()
    t.tap("new")
    t.wait(lambda: len(t.order()) == len(before) + 1 and t.state()["ready"], "Tapping + opens a tab")
    t.settle()
    return next(tab for tab in t.order() if tab not in before)


def tap_tab(t, tab, message="The tapped tab opens"):
    t.tap(t.find(f"tab-{tab}").at(.3))
    t.wait(lambda: t.state()["tab"] == tab, message)
    return t.settle()


def grid(t, pane=None):
    size = t.state()["panes"][str(pane or t.state()["pane"])]
    return size["columns"], size["rows"]


def key(t, name):
    """Tap a key of the strip above the on-screen keyboard."""
    t.tap(f"touch-key-{KEYS.index(name)}")


def clipboard(t, text=None):
    return t.ask("clipboard", **({} if text is None else {"text": text}))["text"]


def straight(t, line):
    """Setup: type a line straight into the app. Android's `input` knows only ASCII,
    and gives up on keys that a busy emulator takes too long to handle."""
    from harness import Test
    Test.type(t, line, enter=True)


def python(t, source, ready=None):
    """Run a Python program in the focused terminal."""
    path = t.home / f"fixture-{len(source)}.py"
    path.write_text(source)
    straight(t, f"python3 {path}")
    if ready:
        pane = t.state()["pane"]
        t.wait(lambda: ready in t.text(pane), f"The program is ready ({ready})", 20)


def cell(t, pane, column, row):
    """The middle of a character cell on screen."""
    state = t.state()
    metrics, scale = state["metadata"][str(pane)]["font_metrics"], state["view"]["scale"]
    x, y = t.find(f"terminal-surface-{pane}").bounds[:2]
    return x + (column + .5) * metrics["width"] * scale, y + (row + .5) * metrics["height"] * scale



def inside(outer, inner, slack=2):
    return (inner[0] >= outer[0] - slack and inner[1] >= outer[1] - slack
            and inner[0] + inner[2] <= outer[0] + outer[2] + slack and inner[1] + inner[3] <= outer[1] + outer[3] + slack)


def released(t, first):
    """What every touch case ends with."""
    t.check(str(first) in t.state()["metadata"] and t.pid(first), "The first terminal survives")
    # The last action may still be playing, longer on a slow emulator.
    deadline = time.monotonic() + 5
    while (left := t.state()["moving"]) and time.monotonic() < deadline:
        time.sleep(.1)
    t.check(not left, "No finger, drag or motion is left behind" + (f" ({left})" if left else ""))


def uncovered(t):
    """Android shows a copied text for some seconds, over the lower left corner."""
    if hasattr(t, "focused"):
        from phone import shell
        t.wait(lambda: "ClipboardOverlay" not in shell("dumpsys", "window", "windows"), "Android's copy preview leaves", 20, quiet=True)


def word(t, pane, column, row):
    """The word a double tap selects there, read with the copy pill."""
    clipboard(t, "")
    uncovered(t)
    double_tap(t, cell(t, pane, column, row))
    t.wait(lambda: t.has("touch-selection-copy"), "The double tap selects and shows the copy pill", quiet=True)
    t.settle()
    t.tap("touch-selection-copy")
    t.wait(lambda: clipboard(t), "The pill copies", quiet=True)
    return clipboard(t)


def close(t, pane):
    t.tap(f"pane-header-{pane}-close")
    t.wait(lambda: t.state()["closing"] or pane not in t.tab_panes(), "The close button acts", quiet=True)
    if t.state()["closing"]:
        t.keys("enter")
    t.wait(lambda: pane not in t.tab_panes(), "The tapped close button closes only that pane")


def relaunch(t, client):
    """Start the app again with other settings, on the same server."""
    if getattr(t, "fingers", None):  # The Android app goes back to its server by itself.
        t.relaunch(client)
        t.wait(lambda: t.window_kind() and t.state()["ready"], "The app returns to its terminal", 40)
        return
    if t.recorder:
        t.recorder.stop()
        (t.folder / "video.mp4").rename(t.folder / "video-first-launch.mp4")
    t.process.terminate()
    t.process.wait(10)
    (t.home / "config/graffitty/client.toml").write_text('language = "en-US"\n' + client)
    t.launch()


def key_look(t, name):
    """A strip key's pixels: a held or locked modifier is drawn differently."""
    return t.pixels(t.capture(draw=True), t.find(f"touch-key-{KEYS.index(name)}").bounds).tobytes()


def scroll_to_row(t, pane, row):
    """Setup: put history row `row` at the top edge with the trackpad."""
    look = lambda: t.state()["panes"][str(pane)]
    t.move(t.find(f"terminal-surface-{pane}"))
    t.scroll((look()["history"] - row - look()["scroll"]) * PER_ROW, steps=20)
    t.wait(lambda: abs(top_row(t, pane) - row) < .01, f"Row {row} is at the top edge", quiet=True)
    t.settle()


PER_ROW = 15  # Trackpad points for one terminal row.


def top_row(t, pane):
    """The history row at the terminal's top edge, with the part scrolled away."""
    look = t.state()["panes"][str(pane)]
    return look["history"] - look["scroll"]


def bring(t, at, scale):
    """Setup: show the layout point `at` in the middle of the window at `scale`."""
    off = lambda: abs(t.settle(30)["view"]["scale"] / scale - 1)
    if hasattr(t, "fingers"):  # Real fingers are not that exact, and a tiny pinch does not count as one.
        for _ in range(4):
            if off() > .03:
                zoom(t, scale / t.state()["view"]["scale"])
        t.need(off() < .03, f"The view can be pinched to {scale:g}x")
    elif off() > .002:
        zoom(t, scale / t.state()["view"]["scale"])
    # A pinch may start with a little slop, so finish with the wheel.
    view = t.settle(30)["view"]
    if abs(view["scale"] / scale - 1) > .002 and not hasattr(t, "fingers"):
        t.move(middle(t))
        t.zoom(scale / view["scale"])
        t.settle()
    # On a phone one long pan would push a finger off the screen, which makes it a pinch.
    reach = (90, 200) if hasattr(t, "fingers") else (math.inf, math.inf)
    for _ in range(12):
        (x, y), (cx, cy) = t.on_sheet(*at), middle(t)
        if abs(x - cx) <= 2 and abs(y - cy) <= 2:
            break
        pan(t, *(max(-most, min(most, far)) for far, most in zip((cx - x, cy - y), reach)))
        t.settle(30)


def under(t, point):
    """The layout point drawn at a window point: the inverse of `on_sheet`."""
    state, top = t.state(), t.bar()
    view, area = state["view"], state["area"]
    return (point[0] - view["x"]) / view["scale"] + area[0], (point[1] - top - view["y"]) / view["scale"] + area[1]


def apart(a, b):
    return max(abs(p - q) for p, q in zip(a, b))


def drag_a_wire(t):
    """Two panes with one port each: connect them by finger, then disconnect."""
    sys.path.append(str(Path(__file__).parents[1] / "agent-graph"))
    from _graph import Graph
    first = t.state()["pane"]
    second = split(t, first)
    graph = Graph(t)
    for pane in (first, second):
        graph.node(pane, name="Android node")
    calm(t)
    t.action("Overview")
    t.settle(30)
    t.wait(lambda: t.has(f"socket-t{first}-true-out") and t.has(f"socket-t{second}-false-in"), "Both sockets are shown")
    size = grid(t, first)
    finger = Finger(t, graph.socket(first, "out", True).at())
    time.sleep(.13)
    end = graph.socket(second, "in").at()
    # An arc: sockets of neighbouring tiles can be closer than a tap's slack.
    finger.by(0, 30).to((end[0], end[1] + 30), .4)
    t.shot("wire")
    finger.to(end, .2).lift()
    name = f"t{first}/out>t{second}/in"
    t.wait(lambda: list(graph.edges(first)) == [name], "The dragged wire joins output to input, once, on the server")
    t.check(grid(t, first) == size, "Dragging a wire leaves the terminal's size alone")
    t.settle(30)
    t.shot("connected")
    graph.ask(first, "graph.disconnect", {"from": f"t{first}", "to": f"t{second}"})
    t.wait(lambda: not graph.edges(first), "Disconnecting removes the wire")
    t.settle(30)
    t.check(not graph.edges(first), "It does not come back")
    names = {node.get("id") or node.get("pane"): node for node in graph.ask(first, "graph.list")["nodes"]}
    t.check({f"t{first}", f"t{second}"} <= set(names), f"Both panes stay nodes ({sorted(names)})")
    return second


def main_view(t):
    """Go to Main View. Its command goes back to the last view when already there."""
    def there(state):
        view = state["view"]
        return abs(view["scale"] - 1) < .001 and abs(view["x"] - state["area"][0]) < 1 and abs(view["y"] + t.bar() - state["area"][1]) < 1
    for _ in range(2):
        state = t.settle(30)
        if there(state):
            return state
        t.action("FitToMainView")
    state = t.settle(30)
    t.need(there(state), f"The view is Main View ({view_text(state)}, {state['framing']})")
    return state


class Relay:
    """Carries a client's connection to the server: it counts the bytes and can cut it."""
    def __init__(self, port):
        self.target, self.links, self.bytes = ("127.0.0.1", port), [], 0
        self.door = socket.create_server(("127.0.0.1", 0))
        self.port, self.open = self.door.getsockname()[1], True
        threading.Thread(target=self.accept, daemon=True).start()

    def accept(self):
        while True:
            try:
                client, _ = self.door.accept()
            except OSError:
                return
            if not self.open:
                client.close()
                continue
            server = socket.create_connection(self.target)
            self.links += [client, server]
            for a, b in ((client, server), (server, client)):
                threading.Thread(target=self.carry, args=(a, b), daemon=True).start()

    def carry(self, source, target):
        try:
            while data := source.recv(65536):
                self.bytes += len(data)
                target.sendall(data)
        except OSError:
            pass
        for link in (source, target):
            try:
                link.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass

    def cut(self):
        """Drop every connection, and refuse new ones until `open` is true again."""
        self.open = False
        for link in self.links:
            try:
                link.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass
        self.links = []

    def close(self):
        self.door.close()
        self.cut()


def remote_server():
    """Server settings that let another client sign in from this Mac."""
    from harness import free_port
    return f'[remote]\nenabled = true\nbind_address = "127.0.0.1"\nport = {free_port()}\n'


def phone(t, url=None, name="phone"):
    """A second copy of the app with touch controls, signed in over the network."""
    remote = t.remote()
    guest = t.guest(name, url or remote["url"], remote["token"])
    guest.args = (*guest.args, "--touch-controls")
    return guest


def servers_page(p):
    """Open the Servers page, a window of its own; input goes there until `workspace`."""
    p.window = None
    home = next(w["id"] for w in p.windows() if w["desktop"])
    p.action("Servers")

    def lists_servers():
        """A panel with a window of its own can come first in the list."""
        for window in p.windows():
            if not window["desktop"]:
                p.window = window["id"]
                if p.has("server-card-0"):
                    return True

    p.wait(lists_servers, "The Servers page lists the server")
    return home


def workspace(p, message="The page closes"):
    """Send input to the workspace again, once the Servers page is gone."""
    p.wait(lambda: all(w["desktop"] for w in p.windows()), message)
    p.window = None


def page_picture(p, name):
    """The pixels of an element of the Servers page."""
    picture = p.capture(draw=True)
    scale = picture.width / next(w["bounds"][2] for w in p.windows() if w["id"] == p.window)
    x, y, w, h = p.find(name).bounds
    return picture.crop([round(n * scale) for n in (x, y, x + w, y + h)]).convert("RGB")


def dot(p, index):
    """The colour of a server card's status dot: green, orange or grey."""
    colors = {"green": (112, 209, 148), "orange": (243, 163, 91), "grey": (167, 169, 181)}
    data = list(page_picture(p, f"server-card-{index}").get_flattened_data())
    return max(colors, key=lambda name: sum(all(abs(a - b) < 14 for a, b in zip(c, colors[name])) for c in data))


def strip(t, on):
    """Tap the keyboard button. On a Mac it shows the key strip, which
    shortens the main area just as an on-screen keyboard does."""
    t.tap(KEYBOARD)
    t.wait(lambda: t.has("touch-keys") == on, f"The key strip {'opens' if on else 'closes'}", quiet=True)
    return t.settle(30)
