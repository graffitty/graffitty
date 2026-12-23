import importlib.util
import sys
from pathlib import Path

spec = importlib.util.spec_from_file_location("_graph", Path(__file__).parents[1] / "agent-graph/_graph.py")
graph = importlib.util.module_from_spec(spec)
spec.loader.exec_module(graph)

SETUP = {"client": '[effects]\nprofile = "off"\n'}  # Typing would move the camera.
# A program that asks for mouse reports and records the bytes it gets.
FIXTURE = r"""import os, sys, termios, tty
old = termios.tcgetattr(0)
tty.setraw(0)
mode = sys.argv[2].encode()
try:
    os.write(1, b'\x1b[?1049h\x1b[?' + mode + b'h\x1b[?1006h\x1b[2J\x1b[5;5H' + 'Alpha 한글 omega'.encode()
             + b'\x1b[7;5H\x1b]8;;https://example.com/\x1b\\Linked words\x1b]8;;\x1b\\')
    with open(sys.argv[1], 'wb', buffering=0) as log:
        while b'\x03' not in (data := os.read(0, 4096)):
            log.write(data)
finally:
    os.write(1, b'\x1b[?' + mode + b'l\x1b[?1006l\x1b[?1049l')
    termios.tcsetattr(0, termios.TCSANOW, old)
"""


def play(t):
    pane = t.state()["pane"]
    graph.Graph(t).node(pane, name="Selection fixture")
    fixture, reports = t.home / "fixture.py", t.home / "reports"
    fixture.write_text(FIXTURE)

    def start(mode):
        reports.unlink(missing_ok=True)
        t.type(f"'{sys.executable}' {fixture} {reports} {mode}", enter=True)
        t.wait(lambda: reports.exists() and "Linked words" in t.text(pane), f"A program with mouse mode {mode} runs", quiet=True)
        t.settle(30)

    def stop():
        t.keys("ctrl+c")
        t.wait(lambda: "Linked words" not in t.text(pane), "The program ends", quiet=True)

    def cell(column, row):
        box, grid = t.find(f"terminal-surface-{pane}").bounds, t.state()["panes"][str(pane)]
        return box[0] + column * box[2] / grid["columns"], box[1] + row * box[3] / grid["rows"]

    def fresh():
        """Typing clears the selection; a Shift+drag would resize it instead."""
        size = len(reports.read_bytes())
        t.type("x")
        t.wait(lambda: len(reports.read_bytes()) > size, "The program reads the key", quiet=True)
        t.settle(30)
        return reports.read_bytes()

    def select(start, end, mods=("shift",), early=True):
        """Drag with modifiers held; Shift is released before the button."""
        t.ask("clipboard", text="NOTHING COPIED")
        t.move(start)
        def send(kind, at, mods, **more):
            t.at = at
            t._show(*at)
            t.send({"type": kind, "x": at[0], "y": at[1], "mods": list(mods), **more})
        t.send({"type": "mods", "mods": list(mods)})
        send("move", start, mods)
        send("down", start, mods, button="left", clicks=1)
        for i in range(1, 21):
            send("move", tuple(a + (b - a) * i / 20 for a, b in zip(start, end)), mods, button="left")
        t.shot("selecting")
        if early:
            mods = ()
            t.send({"type": "mods", "mods": []})
        send("up", end, mods, button="left", clicks=1)
        t.send({"type": "mods", "mods": []})
        t.keys("cmd+c")
        return t.ask("clipboard")["text"]

    text = (4.1, 4.5), (20.1, 4.5)
    for mode in (1000, 1002, 1003):
        t.say(f"Mouse mode {mode}: Shift+drag selects and the program hears nothing")
        start(mode)
        t.move(cell(30, 12))
        before = reports.read_bytes() if mode != 1003 else None
        plain = t.capture()
        copied = select(cell(*text[0]), cell(*text[1]))
        t.check(copied == "Alpha 한글 omega", f"The copied text is exact ({copied!r})")
        heard = reports.read_bytes()
        # Mode 1003 also reports a pointer that moves with no button or Shift.
        presses = [part for part in heard.split(b"\x1b[<")[1:] if not part.startswith(b"35;")]
        t.check(heard == before if before is not None else not presses, f"The program gets no report of it ({heard[-40:]!r})")
        t.drag(cell(*text[0]), cell(*text[1]), seconds=.4)
        t.soon(lambda: b"\x1b[<0;" in reports.read_bytes(), "An ordinary drag still reaches the program")
        stop()

    t.say("Zoomed out, with the graph editable")
    start(1002)
    t.move(t.find(f"terminal-surface-{pane}").at())
    t.pinch(.7)
    t.settle(30)
    t.check(abs(t.state()["zoom"] - .7) < .03, "The view is at 0.7x")
    t.check(any("graph" in e.name for e in t.elements()), "The graph is drawn")
    selected = t.state()["layout"]["layout"]["tabs"][str(t.state()["tab"])]["graph_visual"]
    copied = select(cell(*text[0]), cell(*text[1]))
    t.check(copied == "Alpha 한글 omega", f"The copied text is exact ({copied!r})")
    t.check(reports.read_bytes() == b"", "The program gets no report of it")
    t.check(t.tab_layout()["graph_visual"] == selected, "The graph is unchanged")
    t.say("With Shift+Control and Shift+Command over a link")
    for extra in ("ctrl", "cmd"):
        before = fresh()
        copied = select(cell(4.1, 6.5), cell(15.9, 6.5), ("shift", extra), early=False)
        t.check(copied == "Linked words", f"Shift+{extra} selects the link's text ({copied!r})")
        t.check(reports.read_bytes() == before, "The program gets no report of it")
    t.check(not t.ask("guard")["blocked"], "No link opens")
    t.say("Shift+Alt selects a rectangle")
    fresh()
    copied = select(cell(4.1, 4.5), cell(9.9, 6.5), ("shift", "alt"), early=False)
    t.check([line.rstrip() for line in copied.splitlines()] == ["Alpha", "", "Linked"], f"Only those columns are copied ({copied!r})")
    t.drag(cell(*text[0]), cell(*text[1]), seconds=.4)
    t.soon(lambda: b"\x1b[<0;" in reports.read_bytes(), "An ordinary drag still reaches the program")
    stop()
