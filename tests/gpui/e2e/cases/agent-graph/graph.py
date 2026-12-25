"""Edit wires, watch deliveries, zoom with ports, and what an edge lets a node read.

Every node is a shell with a made-up identity: no agent runs here."""
import json
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parents[1] / "sessions"))
from _apps import App  # noqa: E402
from _graph import Graph, wire  # noqa: E402

CLIENT = '[terminal]\ncursor_blink = "off"\n[world]\npath = "flat-2d"\n'
SETUP = {"client": CLIENT}
TIMEOUT = 480
SIZE = (480, 320)


def nodes(t, names):
    """One floating pane per name, all in one tab, as graph nodes."""
    panes = [t.state()["pane"]]
    for _ in names[1:]:
        panes.append(t.split(panes[-1], "split_down" if len(panes) % 2 else "split_right"))
    graph = Graph(t)
    for pane, name in zip(panes, names):
        graph.node(pane, name=name)
    t.set_physics(False)
    t.set_tiling(False)
    return graph, panes


def arrange(t, spots):
    for pane, (x, y) in spots.items():
        t.place(pane, x, y, *SIZE)
    t.action("Overview")
    t.settle()


def amber(c):
    return c[0] - c[2] > 40 and c[1] - c[2] > 15 and c[0] > c[1]


def red(c):
    # A bright amber mark has more green than blue; the red one has as much.
    return c[0] - c[1] > 60 and c[0] - c[2] > 60 and abs(c[1] - c[2]) < 40


def spots(t, box, color, picture=None):
    """The painted points of one colour in a box: how many, and their middle."""
    picture = picture or t.capture()
    part, scale = t.pixels(picture, box), picture.width / t.state()["size"][0]
    data, width = part.load(), part.width
    found = [(i, j) for i in range(width) for j in range(part.height) if color(data[i, j])]
    if not found:
        return 0, None
    return len(found), (box[0] + sum(p[0] for p in found) / len(found) / scale, box[1] + sum(p[1] for p in found) / len(found) / scale)


class Wires:
    """Gestures on wires, and what they leave behind."""
    def __init__(self, t, graph, asker):
        self.t, self.graph, self.asker = t, graph, asker

    def edges(self):
        return self.graph.edges(self.asker)

    def join(self, source, target, **extra):
        reply = self.graph.connect(source, target, asker=source, **{"send": True, **extra})
        self.t.need("result" in reply, "The wire connects")
        name = f"t{source}/out>t{target}/in"
        self.t.wait(lambda: name in self.edges(), "It is listed", quiet=True)
        self.t.settle()
        return name

    def clear(self):
        for edge in self.edges().values():
            self.graph.ask(int(edge["from"][1:]), "graph.disconnect", {k: edge[k] for k in ("from", "to", "from_port", "to_port")})
        self.t.wait(lambda: not self.edges() and not self.graph.visual()["reroutes"], "No wire is left", quiet=True)
        self.t.settle()

    def stroke(self, start, end, *mods):
        """Draw a line with the right button and these keys held."""
        t = self.t
        t.move(start)
        t.mods = list(mods)
        t.press("right")
        t.move(end, seconds=.4)
        t.release()
        t.mods = []

    def between(self, source, target, share=.5):
        (a, b), (c, d) = self.graph.socket(source, "out", True).at(), self.graph.socket(target, "in").at()
        return a + (c - a) * share, b + (d - b) * share


def editing(t, w, a, b, c):
    graph = w.graph
    ab, ac = (f"t{a}/out>t{x}/in" for x in (b, c))
    arrange(t, {a: (-1000, 0), b: (1200, 0), c: (1200, 900)})
    t.say("Drag from an output to an input")
    t.move(graph.socket(a, "out", True))
    t.press()
    aim = graph.socket(b, "in").at()
    t.move((aim[0] - 150, aim[1] + 60), seconds=.5)
    middle = (t.at[0] + graph.socket(a, "out", True).at()[0]) / 2
    drawn = lambda: spots(t, (middle - 20, 60, 40, 600), wire)[0]
    t.soon(drawn, "A wire follows the pointer")
    t.check(not w.edges(), "Until the drop, nothing is connected")
    t.shot("dragging")
    t.move(aim)
    t.release()
    t.wait(lambda: list(w.edges()) == [ab], "The drop connects them")
    t.keys("cmd+z")
    t.wait(lambda: not w.edges(), "Undo removes the new connection")
    t.settle()
    t.keys("cmd+shift+z")
    t.wait(lambda: ab in w.edges(), "Redo brings it back")
    t.settle()
    t.keys("cmd+z")
    t.keys("cmd+shift+z")
    time.sleep(1)  # Long enough for both to be done.
    t.check(ab in w.edges(), "Undo and Redo right after each other leave it connected")
    if ab not in w.edges():
        t.keys("cmd+shift+z")
        t.wait(lambda: ab in w.edges(), "A later Redo brings it back", quiet=True)
    t.settle()
    t.soon(drawn, "Its wire is painted")

    t.say("Pause it")
    w.clear()
    w.join(a, b)
    graph.ask(a, "graph.emit", {"output": "out", "payload": "waiting"})
    waiting = lambda: graph.ask(b, "graph.inbox")["events"]
    t.wait(lambda: len(waiting()) == 1, "A message waits at the receiver", quiet=True)
    x, y = w.between(a, b)
    w.stroke((x, y - 45), (x, y + 45), "ctrl", "alt")
    t.wait(lambda: w.edges()[ab]["muted"], "Control-Option-right-drawing over it pauses it")
    t.check(not waiting(), "That cancels the waiting message")
    t.check("error" in graph.rpc(a, "graph.emit", {"output": "out", "payload": "no"}), "A paused wire refuses new ones")
    t.settle()
    t.shot("paused")
    t.keys("cmd+z")
    t.wait(lambda: not w.edges()[ab]["muted"], "Undo resumes it")
    t.check(not waiting(), "Without the cancelled message")
    t.wait(lambda: not spots(t, (x - 200, y - 20, 400, 40), red)[0], "The mark of the cancelled message leaves", quiet=True)

    t.say("Move an end")
    t.drag(graph.socket(b, "in").at(), graph.socket(c, "in").at(), seconds=.6)
    t.wait(lambda: list(w.edges()) == [ac], "Dragged from one input to another, the wire moves")
    t.check(w.edges()[ac]["send"] and not w.edges()[ac]["read"], "It keeps its permissions")
    t.keys("cmd+z")
    t.wait(lambda: list(w.edges()) == [ab], "Undo moves it back")
    t.settle()

    t.say("All wires of an output at once")
    w.join(a, c)
    both = w.edges()
    out = graph.socket(a, "out", True).at()
    def pull(end):
        t.move(out)
        t.mods = ["ctrl"]
        t.press()
        t.move(end, seconds=.5)
    empty = out[0] + 80, out[1] - 200
    near = lambda pane: spots(t, (graph.socket(pane, "in").at()[0] - 60, graph.socket(pane, "in").at()[1] - 40, 40, 80), wire)[0]
    pull(empty)
    t.check(w.edges() == both, "Held in the air, both are still connected")
    t.shot("both-lifted")
    t.keys("escape")
    t.release()
    t.mods = []
    t.settle()
    t.check(w.edges() == both, "Escape, then the release, changes nothing")
    t.check(near(b) and near(c), "Both wires are painted")
    pull(empty)
    t.release()
    t.mods = []
    t.wait(lambda: not w.edges(), "Dropped on empty space, both are disconnected")
    t.keys("cmd+z")
    t.wait(lambda: set(w.edges()) == {ab, ac}, "One undo restores both")
    t.settle()

    t.say("A shared dot")
    x, y = graph.socket(a, "out", True).at()
    w.stroke((x + 90, y - 120), (x + 90, y + 160), "shift")
    t.wait(lambda: len(graph.visual()["reroutes"]) == 1, "Shift-right-drawing over both adds one dot")
    t.settle()
    dot = next(iter(graph.visual()["reroutes"]))
    before = graph.visual()
    t.check(before["routes"] == {ab: [dot], ac: [dot]} and w.edges().keys() == {ab, ac}, "Both share it, and no connection is added")
    at = t.on_sheet(*before["reroutes"][dot]["position"])
    stem = (x + at[0]) / 2
    t.drag(at, (at[0], at[1] - 70))
    t.wait(lambda: graph.visual() != before, "The dot moves")
    t.keys("cmd+z")
    t.wait(lambda: graph.visual() == before, "Undo moves it back")
    t.settle()
    w.stroke((stem, at[1] - 60), (stem, at[1] + 60), "ctrl", "alt")
    t.wait(lambda: all(e["muted"] for e in w.edges().values()), "Pausing the shared part pauses both")
    t.shot("shared-paused")
    t.keys("cmd+z")
    t.wait(lambda: not any(e["muted"] for e in w.edges().values()), "One undo resumes both")
    t.settle()

    t.say("Keys go to the terminal while a dot is selected")
    t.click(t.find(f"pane-header-{a}").at(.3))
    t.click(at)
    t.settle()
    t.soon(lambda: spots(t, (at[0] - 9, at[1] - 9, 18, 18), amber)[0], "A click selects the dot")
    t.type("ab")
    for key in ("backspace", "backspace", "delete", "f", "ctrl+u", "alt+u", "ctrl+u", "ctrl+z"):
        t.keys(key)
    t.run("echo KEYS-$((40+2))", a, "KEYS-42")
    t.check(graph.visual() == before and w.edges().keys() == {ab, ac}, "No key edits the graph")
    w.clear()

    t.say("Two wires into one input")
    arrange(t, {a: (-1000, -400), b: (-1000, 900), c: (1200, 250)})
    ac, bc = w.join(a, c), w.join(b, c)
    x, y = graph.socket(c, "in").at()
    follow = graph.wire_near(x - 130, y + 5, y + 200)
    t.move((x, y))
    t.press()
    t._show(*follow)
    t.send({"type": "move", "x": follow[0], "y": follow[1], "button": "left"})
    t.move((x - 60, y + 230), seconds=.4)
    t.shot("picked")
    t.release()
    t.wait(lambda: len(w.edges()) == 1, "Following one of them picks it")
    t.check(list(w.edges()) == [ac], "It is the one that was followed")
    t.keys("cmd+z")
    t.wait(lambda: set(w.edges()) == {ac, bc}, "Undo brings it back")
    w.clear()

    t.say("One wire each way")
    arrange(t, {a: (-1000, 0), b: (1200, 0), c: (1200, 900)})
    ab, ba = w.join(a, b), w.join(b, a)
    x, y = w.between(a, b)
    (left, top, width, height), zoom = t.box(a), t.box(a)[2] / SIZE[0]
    bottom = top + height
    count, back = spots(t, (x - 10, bottom, 20, 200), wire)
    t.check(count and back[1] - bottom > 30 * zoom, f"The way back runs clear below the panes (by {(back[1] - bottom) / zoom if back else 0:.0f})")
    t.shot("both-ways")
    w.stroke((x, y - 40), (x, y + 40), "ctrl")
    t.wait(lambda: list(w.edges()) == [ba], "Control-right-drawing over the first cuts only that one")
    t.keys("cmd+z")
    t.wait(lambda: set(w.edges()) == {ab, ba}, "Undo restores it")
    w.stroke((x, back[1] - 30), (x, back[1] + 30), "ctrl")
    t.wait(lambda: list(w.edges()) == [ab], "The way back can be cut alone too")
    w.clear()


def patterns(t, w, a, b):
    t.say("Solid, dashed and dotted")
    # A wire's kind comes from its output.
    w.graph.ask(a, "agent.register", {"name": "Source", "inputs": [{"id": "in"}], "outputs": [{"id": "out", "mode": "send"}]})
    y = w.graph.socket(a, "out", True).at()[1]
    left, right = w.graph.socket(a, "out", True).at()[0] + 14, w.graph.socket(b, "in").at()[0] - 14
    def runs():
        """How many separate strokes the straight wire is made of."""
        part = t.pixels(t.capture(), (left, y - 2, right - left, 4))
        data = part.load()
        on = [max(sum(data[i, j]) for j in range(part.height)) for i in range(part.width)]
        middle = (max(on) + min(on)) / 2
        lit = [v > middle for v in on] if max(on) - min(on) > 60 else [True] * len(on)
        return sum(1 for p, q in zip([False, *lit], lit) if q and not p), sum(lit) / len(lit)
    seen = {}
    for label, mode, muted in (("send", "send", False), ("read", "read", False), ("turn", "turn_completed", False), ("muted", "turn_completed", True)):
        w.graph.ask(a, "agent.register", {"name": "Source", "inputs": [{"id": "in"}], "outputs": [{"id": "out", "mode": mode}]})
        name = w.join(a, b, muted=muted)
        t.check(w.edges()[name]["turn_completed"] == (mode == "turn_completed") and w.edges()[name]["send"] == (mode == "send"), f"The wire is made for {mode}")
        seen[label] = runs()
        t.shot(f"pattern-{label}")
        w.clear()
    w.graph.node(a, name="Source")
    t.check(seen["turn"][0] <= 2 and seen["turn"][1] > .95, f"Turn completed is solid ({seen['turn']})")
    for label in ("send", "read"):
        t.check(seen[label][0] > 8, f"An agent's own {label} is dashed ({seen[label]})")
    t.check(seen["muted"][0] > 8 and seen["muted"] != seen["send"], f"A paused wire is dotted, whatever it was ({seen['muted']})")


def delivery(t, w, a, b):
    graph = w.graph
    ab = w.join(a, b)
    t.move((640, t.state()["size"][1] - 90))
    start, end = graph.socket(a, "out", True).at(), graph.socket(b, "in").at()
    y, box = start[1], (start[0] + 8, start[1] - 12, end[0] - start[0] - 16, 24)
    def mark(color):
        """Where a mark is on the wire: colour beside the thin line, except at its arrow."""
        picture = t.capture().convert("RGB")
        scale = picture.width / t.state()["size"][0]
        middle, found = (start[0] + end[0]) / 2, []
        for i in range(int(box[0] * scale), int((box[0] + box[2]) * scale)):
            if abs(i / scale - middle) > 9 and any(color(picture.getpixel((i, int((y + dy) * scale)))) for dy in (-2.4, 2.4)):
                found.append(i / scale)
        return max(found) if found else None

    def flight(act, color, seconds=6.):
        """Every place of a mark, from its first sight until it is gone."""
        act()
        seen, begun = [], time.monotonic()
        while time.monotonic() - begun < seconds:
            now, at = time.monotonic(), mark(color)
            if at is not None:
                seen.append((now, at))
            elif seen and now - seen[-1][0] > .5:
                break
        return seen

    def travels(seen, label):
        places = [p for _, p in seen]
        # At the wire's arrow and at its end the head is hidden, and only the trail behind it is found.
        open_places = [p for p in places if not -32 < p - (start[0] + end[0]) / 2 < 10 and p < end[0] - 40]
        t.check(len(places) > 3 and places[-1] - places[0] > (end[0] - start[0]) * .4 and all(q >= p - 2 for p, q in zip(open_places, open_places[1:])),
                f"{label} ({len(places)} pictures, from {places[0] - start[0]:.0f} to {places[-1] - start[0]:.0f} of {end[0] - start[0]:.0f})" if places else label)
        t.check(places and 1 <= seen[-1][0] - seen[0][0] + .4 and mark(wire) is None and mark(red) is None, "Then the wire is as before")

    def emit(pane=a):
        return graph.ask(pane, "graph.emit", {"output": "out", "payload": "hello"})["events"][0]["event_id"]

    t.say("A message that waits")
    t.settle()
    frames = t.state()["frames"]
    time.sleep(1)
    t.check(t.state()["frames"] - frames <= 2, f"A graph at rest draws nothing ({t.state()['frames'] - frames} pictures in a second)")
    first = emit()
    t.soon(lambda: spots(t, box, amber)[0], "It shows an amber mark")
    seen = []
    begun = time.monotonic()
    while time.monotonic() - begun < 1.5:
        picture = t.capture()
        count, at = spots(t, box, amber, picture)
        if count:
            part = t.pixels(picture, box)
            seen.append((at[0], max(c[0] for c in part.get_flattened_data() if amber(c))))
    places, lights = zip(*seen)
    t.check(max(places) - min(places) < 2 and places[0] < start[0] + 60, f"It stays by the sender ({min(places) - start[0]:.0f} to {max(places) - start[0]:.0f} away)")
    t.check(max(lights) - min(lights) > 40, f"And blinks ({min(lights)} to {max(lights)})")
    t.shot("waiting")
    graph.ask(b, "graph.progress", {"event_id": first, "message": "Waiting for another branch"})
    t.soon(lambda: (spots(t, box, amber)[1] or (0,))[0] > end[0] - 150, "Once the receiver holds it, the mark is at its side")
    t.check(len(graph.ask(b, "graph.inbox")["events"]) == 1, "The message still waits")
    before = t.capture()
    t.move(((start[0] + end[0]) / 2 + 60, y))
    t.soon(lambda: t.changed(before, (t.at[0] + 20, y + 24, 300, 60)) > .3, "Resting on the wire opens its note")
    t.shot("note")
    t.move((640, t.state()["size"][1] - 90))
    t.soon(lambda: t.changed(before, ((start[0] + end[0]) / 2 + 80, y + 24, 300, 60)) < .02, "It closes when the pointer leaves")

    t.say("Its delivery")
    seen = flight(lambda: graph.ask(b, "graph.ack", {"event_id": first}), wire)
    travels(seen, "A dot runs along the wire to the receiver")
    t.check(not spots(t, box, amber)[0], "Nothing waits any more")
    t.check("error" in graph.rpc(b, "graph.ack", {"event_id": first}), "The same answer twice is refused")
    t.check(not flight(lambda: None, wire, 1.), "And moves nothing")

    t.say("A reply, a failure and a disconnection")
    ba = w.join(b, a)
    reply = emit(b)
    t.check(not flight(lambda: graph.ask(a, "graph.ack", {"event_id": reply}), wire, 1.5), "A reply does not run on the first wire")
    graph.ask(b, "graph.disconnect", {"from": f"t{b}", "to": f"t{a}", "from_port": "out", "to_port": "in"})
    t.wait(lambda: list(w.edges()) == [ab], "The way back is gone", quiet=True)
    t.settle()
    failing = emit()
    t.wait(lambda: spots(t, box, amber)[0], "The next message waits", quiet=True)
    travels(flight(lambda: graph.ask(b, "graph.ack", {"event_id": failing, "status": "failed: no reader"}), red), "A failed one is a red cross")
    emit()
    t.wait(lambda: spots(t, box, amber)[0], "Another message waits", quiet=True)
    cut = {"from": f"t{a}", "to": f"t{b}", "from_port": "out", "to_port": "in"}
    travels(flight(lambda: graph.ask(a, "graph.disconnect", cut), red), "Disconnecting sends a red cross on, though the wire is gone")
    t.check(not spots(t, box, amber)[0] and not w.edges(), "Nothing is left of it")

    t.say("A new wire in the same place")
    w.join(a, b)
    emit()
    t.wait(lambda: spots(t, box, amber)[0], "A message waits", quiet=True)
    graph.ask(a, "graph.disconnect", cut)
    graph.ask(a, "graph.connect", {**cut, "send": True})
    t.wait(lambda: mark(red) is None and not spots(t, box, red)[0], "The old one leaves", quiet=True)
    t.settle()
    t.check(not spots(t, box, amber)[0] and mark(wire) is None and not graph.ask(b, "graph.inbox")["events"], "It has none of the old one's messages or marks")
    w.clear()


def zooming(t, w, a, b, c):
    t.say("Ports stay on their panes while zooming")
    w.join(a, b)
    def sample():
        """How far each port is from where its pane, in the same picture, puts it."""
        found = {e.name: e.bounds for e in t.elements()}
        worst = 0
        for pane in (a, b, c):
            if f"pane-{pane}" not in found:
                continue
            x, y, width, height = found[f"pane-{pane}"]
            zoom = width / SIZE[0]
            for name, at in ((f"socket-t{pane}-true-out", x + width + 6 * zoom), (f"socket-t{pane}-false-in", x - 6 * zoom)):
                if name in found:
                    left, top, w_, h_ = found[name]
                    worst = max(worst, abs(left + w_ / 2 - at), abs(top + h_ / 2 - y - height / 2))
                    ports.add(name)
        zooms.add(round(found[f"pane-{a}"][2], 1)) if f"pane-{a}" in found else None
        return worst
    x, y, width, height = t.state()["area"]
    t.move((x + width / 2, y + height / 2 + 60))
    def wheel():
        for i in range(12):
            t.scroll(1 if i < 6 else -1, mods=("cmd",), lines=True)
            until = time.monotonic() + .12
            while time.monotonic() < until:
                yield
    def pinch():
        px, py = t.at
        t.send(dict(type="pinch", x=px, y=py, delta=0, phase="started"))
        for i in range(60):
            t.send(dict(type="pinch", x=px, y=py, delta=.03 if i // 15 % 2 == 0 else -.03, phase="moved"))
            yield
        t.send(dict(type="pinch", x=px, y=py, delta=0, phase="ended"))
    def glide():
        for action in ("FitToMainView", "Overview"):
            t.action(action)
            until = time.monotonic() + 2
            while time.monotonic() < until and (t.state()["moving"] or until - time.monotonic() > 1.7):
                yield
    for label, steps in (("The mouse wheel", wheel), ("A pinch", pinch), ("Fitting the view", glide)):
        ports, zooms, off = set(), set(), []
        with t.slow_motion():
            for _ in range(4):  # A busy Mac draws few sizes at once.
                for _ in steps():
                    off.append(sample())
                if len(zooms) > 8:
                    break
        t.check(len(zooms) > 8 and len(ports) >= 4 and max(off) <= 1, f"{label}: every port is within a point of its place (off by {max(off):.2f}, at {len(zooms)} sizes)")
        t.settle()
    w.clear()


COLORS = ("#ff0000", "#00ff00", "#0000ff", "#ffff00", "#ff00ff")


def compact(t, touch):
    """A pane with five outputs, seen at a quarter of its size."""
    t.say("Five outputs, with touch controls" if touch else "Five outputs, with a mouse")
    source = t.state()["pane"]
    target = t.split(source)
    third = t.split(target, "split_down")
    graph = Graph(t)
    graph.node(source)
    graph.ask(source, "agent.register", {"name": "Five", "inputs": [{"id": "in"}], "outputs": [
        {"id": f"out{i}", "name": f"Output {i}", "color": color, "line_style": "dashed" if i == 0 else "solid"} for i, color in enumerate(COLORS)]})
    graph.node(target)
    graph.node(third)
    t.set_physics(False)
    t.set_tiling(False)
    for i in range(5):
        reply = graph.connect(source, target, f"out{i}", "in", send=True)
        t.need("result" in reply, f"Output {i} connects")
    saved = graph.edges(source)

    def quarter(height):
        for pane, x, y, h in ((source, -1400, 0, height), (target, 900, -200, 800), (third, 900, 1300, 800)):
            t.place(pane, x, y, 640, h)
        t.action("Overview")
        t.settle()
        x, y, width, h = t.state()["area"]
        for _ in range(4):
            scale = t.box(target)[2] / 640
            if abs(scale - .25) < .002:
                break
            t.move(t.on_sheet(0, 600))
            t.pinch(.25 / scale)
            t.settle()
        t.check(abs(t.box(target)[2] / 640 - .25) < .005, f"The view is at a quarter ({t.box(target)[2] / 640:.3f})")

    outputs = lambda: [e for e in t.elements() if e.name.startswith(f"socket-t{source}-true-")]
    quarter(800)
    x, y, width, height = t.box(source)
    ports = sorted(outputs(), key=lambda e: e.bounds[1])
    t.check([e.name[-4:] for e in ports] == [f"out{i}" for i in range(5)], f"A pane {height:.0f} points high shows all five")
    centres = [e.bounds[1] + e.bounds[3] / 2 for e in ports]
    gaps = [q - p for p, q in zip(centres, centres[1:])]
    if touch:
        t.check(all(min(e.bounds[2:]) >= 43.9 for e in ports), "Each has room for a finger, 44 points")
    t.check(min(gaps) >= (43.9 if touch else 27.9), f"They do not overlap ({min(gaps):.0f} points apart)")
    t.check(centres[0] >= y + 3.9 and centres[-1] <= y + height - 3.9, "All dots are beside the pane")
    picture = t.capture().convert("RGB")
    scale = picture.width / t.state()["size"][0]
    for i, port in enumerate(ports):
        cx, cy = port.at()
        want = tuple(int(COLORS[i][n:n + 2], 16) for n in (1, 3, 5))
        t.check(max(abs(p - q) for p, q in zip(picture.getpixel((int(cx * scale), int(cy * scale))), want)) < 40, f"Output {i} has its own colour")
    t.shot("five-touch" if touch else "five-mouse")
    t.move(ports[0])
    t.press()
    t.release()
    t.settle()
    t.check(graph.edges(source) == saved, "Pressing one and letting go changes nothing")

    t.say("The same in 80 points")
    quarter(320)
    t.wait(lambda: len(outputs()) == 1, "They become one stack")
    stack = outputs()[0]
    t.check(stack.bounds[3] >= (44 if touch else 27) and stack.bounds[3] == round(stack.bounds[3]), f"It is {stack.bounds[3]:g} points high")
    t.check(graph.edges(source) == saved and abs(t.rect(source)[3] - 320) < 1, "The connections and the pane's size are as before")
    t.shot("stack-touch" if touch else "stack-mouse")
    goal = graph.socket(third, "in").at()
    if touch:
        t.swipe(stack.at(), goal, seconds=.6)
    else:
        t.drag(stack.at(), goal, seconds=.6)
    menu = lambda: [e for e in t.elements() if "port-menu" in "/".join(e.path)]
    t.wait(menu, "Dropping it on an input asks which output")
    t.shot("menu-touch" if touch else "menu-mouse")
    t.check(graph.edges(source) == saved, "Until then nothing is connected")
    items = lambda: [e for e in t.elements() if e.name.startswith("port-menu-")]
    t.check(len(items()) == 5, "It lists all five")
    if touch:
        t.tap(items()[3])
    else:
        t.click(items()[3])
    chosen = f"t{source}/out3>t{third}/in"
    t.wait(lambda: chosen in graph.edges(source), "The chosen output is connected")
    t.check(graph.edges(source) == {**saved, chosen: graph.edges(source)[chosen]}, "It alone was added")
    t.settle()
    t.check(not menu(), "The menu is closed")


def authority(t, w, a, b):
    """What a node may read and gets, as the wires change."""
    graph, history = w.graph, t.home / "history.jsonl"
    history.write_text(json.dumps({"message": {"role": "assistant", "content": [{"text": "PRIVATE_HISTORY"}]}}) + "\n")
    t.say("A session file, read through a wire")
    def event(pane, name, provider="claude", **more):
        return graph.ask(pane, "agent.event", {"provider": provider, "event": name, "integrated": True, **more})
    event(a, "SessionStart")
    wired = {"from": f"t{a}", "to": f"t{b}", "from_port": "turn_completed", "to_port": "in"}
    graph.ask(a, "graph.connect", {**wired, "read": True, "turn_completed": True, "send": False})
    event(b, "SessionStart", "telegram")
    event(a, "UserPromptSubmit", session_id="smoke-session")
    event(a, "Ready", transcript_path=str(history))
    reply = graph.ask(b, "graph.read", {"node": f"t{a}"})
    t.check(reply["sessions"][0]["path"] == str(history) and reply["size"] > 0, "A read gives the file's place and size")
    t.check("text" not in reply and "PRIVATE_HISTORY" not in json.dumps(reply), "But not what it says")
    t.check("PRIVATE_HISTORY" in graph.ask(b, "graph.read", {"node": f"t{a}", "offset": 0})["text"], "Asked for a part, it gives the text")
    events = lambda: graph.ask(b, "graph.inbox")["events"]
    event(a, "Stop", text="APPROVED: test complete")
    t.check([e["text"] for e in events()] == ["APPROVED: test complete"], "The end of a turn arrives once, with its text")
    event(a, "Stop", text="APPROVED: test complete")
    t.check(len(events()) == 1, "The same end again adds nothing")

    t.say("Without the wire")
    graph.ask(a, "graph.disconnect", wired)
    t.check(not events(), "The waiting message is cancelled")
    denied = graph.rpc(b, "graph.read", {"node": f"t{a}"}).get("error", {})
    t.check(denied.get("code") == "connection_changed" and not denied["adjacent"]["incoming"], f"Reading is refused, with the wires as they are ({denied.get('code')})")
    first, second = event(b, "PreToolUse", "telegram"), event(b, "PostToolUse", "telegram")
    t.check(first["graph_changed"] and not first["adjacent"]["incoming"], "The next hook tells of the change")
    t.check(not second["graph_changed"], "The one after it does not repeat it")
    graph.ask(a, "graph.connect", {**wired, "read": True, "turn_completed": True, "send": False})
    again = event(b, "PreToolUse", "telegram")
    t.check(again["graph_changed"] and len(again["adjacent"]["incoming"]) == 1, "Connecting again is told too")
    t.check(graph.ask(b, "graph.read", {"node": f"t{a}"})["sessions"][0]["path"] == str(history), "And the file can be read again")
    event(a, "SessionEnd")
    status = lambda: next(n for n in graph.ask(b, "graph.list")["nodes"] if n["node"] == f"t{a}")["status"]
    t.soon(lambda: status() == "offline", "The end of the session shows")


def play(t):
    graph, (a, b, c) = nodes(t, ("Source", "Review", "Check"))
    w = Wires(t, graph, a)
    shells = [t.pid(pane) for pane in (a, b, c)]
    editing(t, w, a, b, c)
    patterns(t, w, a, b)
    delivery(t, w, a, b)
    zooming(t, w, a, b, c)
    authority(t, w, a, b)
    t.check([t.pid(pane) for pane in (a, b, c)] == shells, "Every shell is still the same")
    for touch in (False, True):
        with App(t, "touch" if touch else "mouse", client=CLIENT, args=("--touch-controls",) if touch else ()) as app:
            compact(app, touch)
