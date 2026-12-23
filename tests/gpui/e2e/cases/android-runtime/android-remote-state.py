"""The phone and a computer look at the same server: text, colours, graph, status,
sizes and tabs agree, also after the phone was cut off. A wrong password shows nothing.

The computer is this Mac's app without a window.

Not covered: a limit for typing times. They are printed, not judged: an emulator on a
shared Mac says nothing about a phone's speed."""
import runpy
import time
from pathlib import Path
from urllib.parse import urlsplit

from _agents import Graph, tell
from _phone import SERVERS, choose
from _touch import Finger, Relay, calm, cell, close, main_view, new_tab, no_physics, released, straight, tap_tab
from phone import adb

lifecycle = runpy.run_path(str(Path(__file__).parent / "android-lifecycle.py"))
form = lifecycle["form"]
SETUP = {"connect": False}
TIMEOUT = 600
SAID = "REMOTE_OK 한글 e\u0301 😀"  # The accent is a separate character.
RUNNING = 138, 180, 248


def play(t):
    remote = t.remote()
    relay = Relay(urlsplit(remote["url"]).port)
    adb("reverse", f"tcp:{relay.port}", f"tcp:{relay.port}")
    try:
        with t.guest("computer", remote["url"], remote["token"]) as pc:
            shared(t, pc, relay)
    finally:
        adb("reverse", "--remove", f"tcp:{relay.port}", check=False)
        relay.close()


def connected(t):
    """Whether the first card has a green dot, on a list without a workspace behind it."""
    picture = t.capture()
    scale = picture.width / t.windows()[0]["bounds"][2]
    x, y, w, h = t.find("server-card-0").bounds
    card = picture.crop([round(n * scale) for n in (x, y, x + w, y + h)]).convert("RGB")
    return sum(g > 180 and r < 140 and b < 190 for r, g, b in card.get_flattened_data()) > 20


def shared(t, pc, relay):
    t.say("Setup: the computer has two tabs, and a wire between two panes")
    pc.wait(lambda: pc.state()["ready"], "The computer joins", quiet=True)
    pc.settle(30)
    pc.labelled_tabs("DESKTOP", "REMOTE")
    first, second = pc.order()
    source = pc.tab_panes(first)[0]
    mate, target = pc.split(source), pc.tab_panes(second)[0]
    graph = Graph(pc)
    for pane in (source, mate):
        graph.node(pane, name="Remote graph fixture")
    t.need("error" not in graph.connect(source, mate, send=True), "Two panes are connected in the graph")
    calm(pc)
    pc.select_tab(0)
    pc.click(pc.find(f"pane-header-{source}").at(.3))  # A tab has the name of its focused pane.
    pc.wait(lambda: pc.state()["pane"] == source, "The computer is on its first pane", quiet=True)
    pids = {pane: pc.pid(pane) for pane in (source, mate, target)}
    kept = pc.state()["tab"], pc.state()["pane"]
    here = lambda: t.check((pc.state()["tab"], pc.state()["pane"]) == kept, "The computer keeps its tab and pane")

    t.say("Sign in with a wrong password")
    t.tap("add-server")
    form(t, {0: "Test Mac", 2: f"ws://127.0.0.1:{relay.port}", 3: "not-the-password"})
    t.wait(lambda: t.has("server-card-0"), "Its card is in the list", 30)
    time.sleep(3)
    t.check(not connected(t) and not t.window_kind(), "The server refuses it, and no terminal of it is shown")
    t.shot("refused")
    t.tap("server-more-0")
    t.wait(lambda: t.has("server-edit"), "Its menu opens", quiet=True)
    t.tap("server-edit")
    form(t, {3: t.remote()["token"]})
    t.enter()

    t.say("The phone shows what the computer made")
    t.wait(lambda: [title.strip() for title in t.titles()] == ["DESKTOP", "REMOTE"], "Both tabs are there, by name")
    tap_tab(t, first)
    t.action("Overview")
    t.settle(30)
    t.wait(lambda: t.has("graph-diagram"), "The wire between the panes is drawn")
    box = t.box(source)
    blue = lambda: sum(all(abs(a - b) < 26 for a, b in zip(p, RUNNING))
                       for p in t.pixels(t.capture(), [box[0], max(0, box[1] - 90), 230, 84]).get_flattened_data())
    before = blue()
    t.shot("graph")
    tell(graph, source, "UserPromptSubmit", "remote-state")  # A plain node is busy only while it holds an event.
    t.wait(lambda: blue() > before + 20, "A pane's label shows at once that its node is busy")
    t.shot("busy")
    main_view(t)
    tap_tab(t, second)
    t.check(t.state()["pane"] == target and t.pid(target) == pids[target], "The second tab has the same shell")
    here()

    t.say("Type on the phone, with the same tab open on the computer")
    pc.select_tab(1)
    pc.settle(30)
    kept = pc.state()["tab"], pc.state()["pane"]
    straight(t, "clear; printf '\\033[31mREMOTE_\\033[0mOK 한글 e\\314\\201 😀\\n'")
    for app, name in ((t, "phone"), (pc, "computer")):
        app.wait(lambda: SAID in app.text(target), f"The {name} has the text, with its Korean, accent and emoji")
    calm(t)
    red = sum(r > 150 and g < 110 and b < 120 for r, g, b in t.pixels(t.capture(), t.find(f"terminal-surface-{target}").bounds).get_flattened_data())
    t.check(red > 40, "The coloured part is red")
    t.shot("typed")
    picture, row = t.capture(), t.text(target).split("\n").index(SAID)

    def ink(column, wide=1):
        """Whether anything is drawn in these character cells."""
        x, y = cell(t, target, column, row)
        return sum(max(c) > 110 for c in t.pixels(picture, [x - 3, y - 8, 10 * wide - 4, 16]).get_flattened_data()) > 5
    # REMOTE_OK, a space, two two-cell letters, a space, one cell of e with its accent, a space, two cells of emoji.
    t.check(ink(10, 2) and ink(12, 2) and not ink(14) and ink(15) and not ink(16) and ink(17) and ink(18) and not ink(19),
            "Korean and emoji take two cells, a combined letter one")
    t.type("sleep 60", enter=True)
    time.sleep(1)
    t.keys("ctrl+c")
    t.type("echo KEY-$((40+2))", enter=True)
    t.wait(lambda: "KEY-42" in t.text(target), "Ctrl+C stops a program")
    times = []
    for number in range(12):
        asked = time.monotonic()
        straight(t, f"echo P{number}-$((90+{number}))")
        t.wait(lambda: f"P{number}-{90 + number}" in t.text(target), "A command answers", quiet=True)
        times.append(time.monotonic() - asked)
    times.sort()
    t.check(len(times) == 12, f"Twelve quick commands all answer (half within {times[6] * 1000:.0f} ms, the slowest {times[-1] * 1000:.0f} ms)")

    t.say("Make the terminal smaller on the phone")
    calm(t)
    main_view(t)
    no_physics(t)
    t.set_tiling(False)
    t.settle(30)
    size = lambda app: tuple(app.state()["panes"][str(target)][key] for key in ("columns", "rows"))
    x, y, w, h = t.state()["area"]
    t.place(target, x - 20, y + 4, w - 14, h - 8)  # At the screen's right edge Android takes a finger as Back.
    t.settle(30)
    old, box = size(t), t.box(target)
    # A pane stays at least 320 wide, so it loses only a few columns.
    for start, by in (((box[0] + box[2] - 2, box[1] + box[3] / 2), (-70, 0)), ((box[0] + 100, box[1] + box[3] - 2), (0, -300))):
        finger = Finger(t, start).by(*by, .8)
        time.sleep(.2)
        finger.lift()
        t.settle(30)
    t.wait(lambda: size(t)[0] < old[0] and size(t)[1] < old[1], "Dragging its edges takes columns and rows away")
    new, rect = size(t), t.rect(target)
    t.wait(lambda: size(pc) == new and max(abs(a - b) for a, b in zip(pc.rect(target), rect)) < 1, f"The computer has the same size and place ({new[0]}x{new[1]})")
    t.type("clear; stty size", enter=True)
    t.wait(lambda: f"{new[1]} {new[0]}" in t.text(target), "So has the shell")
    t.shot("resized")
    here()

    t.say("Cut the phone off, and go on at the computer")
    calm(t)
    relay.cut()
    graph.ask(source, "graph.list")
    pc.type("echo WHILE_$((40+2))_AWAY", enter=True)
    pc.wait(lambda: "WHILE_42_AWAY" in pc.text(target), "The computer's command answers")
    t.check("WHILE_42" not in t.text(target), "The phone does not know")
    calm(pc)
    pc.select_tab(0)
    kept = pc.state()["tab"], pc.state()["pane"]
    relay.open = True

    def missed():
        try:
            return "WHILE_42_AWAY" in t.text(target)
        except RuntimeError:  # Its pane is back before its text.
            return False
    t.wait(missed, "The phone is back by itself, with the output", 60)
    t.check("session" not in t.state()["moving"], "Coming back plays no session change")
    t.settle(30)
    t.check(t.state()["tab"] == second and t.state()["pane"] == target, "It is on its own tab")
    t.check(size(t) == new and max(abs(a - b) for a, b in zip(t.rect(target), rect)) < 1, "The terminal has the size and place from before")
    t.check(t.pid(target) == pids[target], "And the same shell")
    t.type("echo BACK-$((40+2))", enter=True)
    t.wait(lambda: "BACK-42" in t.text(target), "It takes typing")
    t.shot("back")

    t.say("An idle terminal sends nothing")
    calm(t)
    time.sleep(1)
    before = relay.bytes
    time.sleep(.75)
    # The readings and a keep-alive are small; a terminal picture is not.
    t.check(relay.bytes - before < 2000, f"No terminal data crosses the network ({relay.bytes - before} bytes)")

    t.say("Open and close a tab on the phone")
    tab = new_tab(t)
    pane = t.state()["pane"]
    pc.wait(lambda: tab in pc.order() and str(pane) in pc.state()["metadata"], "The computer has the new tab")
    calm(t)
    main_view(t)
    close(t, pane)
    pc.wait(lambda: pc.order() == [first, second] and str(pane) not in pc.state()["metadata"], "It is gone on the computer too")
    here()
    t.check(all(pc.pid(p) == pid for p, pid in pids.items()), "Every shell is the same as at the start")
    released(t, target)
