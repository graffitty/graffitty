import sys
import time
from pathlib import Path
from urllib.parse import urlsplit

from _touch import KEYBOARD, Relay, calm, cell, main_view, no_physics, phone, released, remote_server

sys.path.append(str(Path(__file__).parents[1] / "agent-graph"))
from _graph import Graph, wire  # noqa: E402

# The app under test is the computer; the phone signs in to it over the network.
SETUP = {"server_config": remote_server()}


def play(t):
    first = t.state()["pane"]
    t.check(not t.has(KEYBOARD), "The computer's own app has no touch controls")
    t.labelled_tabs("DESKTOP", "REMOTE")
    t.select_tab(1)
    t.settle(30)
    target = t.state()["pane"]
    no_physics(t)
    graph = Graph(t)
    # A connection stays within one tab, so its other node is beside it.
    peer = t.split(target)
    for pane, name in ((target, "Remote node"), (peer, "Peer node")):
        graph.node(pane, name=name)
    reply = graph.connect(target, peer, send=True)
    t.need("result" in reply, f"The computer connects two nodes ({reply.get('error')})")
    t.click(t.find(f"pane-header-{target}").at(.3))
    t.wait(lambda: t.state()["pane"] == target, "The first node has the keyboard", quiet=True)
    t.select_tab(0)
    t.settle(30)
    shell = t.pid(target)
    relay = Relay(urlsplit(t.remote()["url"]).port)
    with phone(t, f"ws://127.0.0.1:{relay.port}") as p:
        connected(t, p, relay, graph, target, peer, shell)
    relay.close()
    released(t, first)


def close_pane(p, pane):
    """Tap its close button, and confirm if the app asks."""
    p.tap(f"pane-header-{pane}-close")
    p.wait(lambda: p.state()["closing"] or f"t{pane}" not in p.state()["rects"], "The close button acts", quiet=True)
    if p.state()["closing"]:
        p.keys("enter")


def connected(t, p, relay, graph, target, peer, shell):
    t.check(p.has(KEYBOARD) and p.has("floating-control-2"), "The phone's app has the touch controls")
    p.wait(lambda: len(p.order()) == 2, "The phone finds both tabs")
    t.check(p.titles() == t.titles() and "REMOTE" in p.titles()[1], f"They have the server's titles ({p.titles()})")
    p.tap(p.find(f"tab-{p.order()[1]}").at(.3))
    p.wait(lambda: str(target) in p.state()["panes"], "The phone opens the other tab by itself")
    p.settle(30)
    p.shot("tab")
    p.tap(p.find(f"pane-header-{target}").at(.3))
    p.wait(lambda: p.state()["pane"] == target, "A tap gives its first pane the keyboard")
    calm(p)
    t.check(t.state()["tab"] != p.state()["tab"], "The computer stays on its own tab")
    look = lambda app: app.state()["panes"][str(target)]
    size = lambda app: (look(app)["columns"], look(app)["rows"])
    meta = p.state()["metadata"][str(target)]
    t.check(p.pid(target) == shell, "It shows the shell that was already running")
    t.check((meta["columns"], meta["rows"]) == size(p) and meta["font_metrics"]["width"] > 0, "The phone's window does not resize it")

    x, y, w, h = p.box(target)
    gap = p.pixels(p.capture(draw=True), [x + w - 4, y + 40, p.box(peer)[0] - x - w + 8, h - 80])
    t.check(sum(map(wire, gap.get_flattened_data())) > 20, "The nodes' connection is drawn on the phone")

    t.say("Nodes and the server's readings")
    p.action("Overview")
    p.settle(30)
    p.wait(lambda: p.has(f"socket-t{target}-false-in"), "The node's socket is drawn on the phone")
    x, y, w, h = p.box(target)
    # The label above a pane: its number, then the server's CPU and memory.
    text = lambda: sum(min(c) > 150 for c in p.pixels(p.capture(draw=True), [x, y - 50, 80, 48]).get_flattened_data())
    p.soon(lambda: text() > 60, "Its label shows the server's readings", 12)
    p.shot("nodes")
    status = lambda: next(n for n in graph.rpc(peer, "graph.list")["result"]["nodes"] if n["node"] == f"t{peer}")["status"]
    # A custom node is busy only while it holds an event; an agent says so itself.
    graph.ask(peer, "agent.event", {"provider": "claude", "event": "SessionStart", "session_id": "phone-1"})
    t.wait(lambda: status() == "idle", "An agent rests in the other node")
    p.settle(30)
    x, y, w, h = p.box(peer)
    before = p.capture(draw=True)
    graph.ask(peer, "agent.event", {"provider": "claude", "event": "UserPromptSubmit", "session_id": "phone-1"})
    t.wait(lambda: status() == "busy", "The node becomes busy on the server")
    p.soon(lambda: p.changed(before, [x - 20, y - 60, w + 40, h + 80]) > .001, "The phone shows the new status", 5)
    p.shot("busy")
    main_view(p)
    p.tap(p.find(f"pane-header-{target}").at(.3))
    p.wait(lambda: p.state()["pane"] == target, "The first pane has the keyboard again", quiet=True)

    t.say("Type on the phone: colours, Korean, emoji")
    p.type("printf '\\033[31mREMOTE_\\033[0mOK 한글 e\u0301 😀\\n'", enter=True)
    p.wait(lambda: "\nREMOTE_OK 한글 e\u0301 😀" in "\n" + p.text(target), "The line comes back whole")
    calm(p)
    row = p.text(target).split("\n").index("REMOTE_OK 한글 e\u0301 😀")
    picture = p.shot("unicode")
    def ink(column, wide=1):
        cx, cy = cell(p, target, column, row)
        return [c for c in p.pixels(picture, [cx - 5, cy - 10, 10 * wide, 20]).get_flattened_data() if max(c) > 110]
    red = [c for c in ink(0) if c[0] > c[1] * 1.6 and c[0] > c[2] * 1.6]
    t.check(len(red) > 10, "The red letters are red")
    # REMOTE_OK, a space, two two-cell characters, a space, one cell of é, a space, two cells of emoji.
    t.check(ink(10, 2) and ink(12, 2) and not ink(14) and ink(15) and not ink(16) and ink(17) and ink(18) and not ink(19),
            "Korean and emoji take two cells, a combined letter one")
    p.type("echo 입력확인", enter=True)
    p.wait(lambda: "\n입력확인" in p.text(target), "Korean typed on the phone reaches the shell")
    p.type("printf 'REMOTE_%s\\n' INTERRUPT_READY; sleep 30", enter=True)
    p.wait(lambda: "REMOTE_INTERRUPT_READY" in p.text(target), "A long command starts")
    p.keys("ctrl+c")
    p.type("printf 'KEY_ENCODING_%s\\n' OK", enter=True)
    p.wait(lambda: "KEY_ENCODING_OK" in p.text(target), "Ctrl+C stops it", 5)

    t.say("Resize the pane on the phone")
    close_pane(p, peer)
    p.wait(lambda: str(peer) not in p.state()["panes"], "The other pane closes")
    p.set_tiling(False)
    calm(p)
    meta = p.state()["metadata"][str(target)]
    metrics, (left, top, right, bottom) = meta["font_metrics"], meta["content_insets"]
    # A third of a cell more: exactly 65 columns could round down to 64.
    want = 65.3 * metrics["width"] + left + right, 18.3 * metrics["height"] + top + bottom
    # The keyboard button covers the corner, so drag the right edge, then the bottom one.
    x, y, w, h = p.rect(target)
    for start, end in (((x + w, y + h / 2), (x + want[0], y + h / 2)), ((x + 200, y + h), (x + 200, y + want[1]))):
        (ax, ay), (bx, by) = p.on_sheet(*start), p.on_sheet(*end)
        inset = (3, 0) if ay == by else (0, 3)
        p.drag((ax - inset[0], ay - inset[1]), (bx - inset[0], by - inset[1]))
        p.settle(30)
        p.say(f"The pane is now {p.rect(target)[2]:.1f} by {p.rect(target)[3]:.1f}, {size(p)}; wanted {want[0]:.1f} by {want[1]:.1f}")
    p.wait(lambda: size(p) == (65, 18), "The shared terminal becomes 65 by 18")
    p.settle(30)
    rect = p.rect(target)
    t.select_tab(1)
    t.wait(lambda: size(t) == (65, 18) and all(abs(a - b) < .5 for a, b in zip(t.rect(target), rect)), "The computer sees the same size and place")

    t.say("Cut the phone's connection while the computer goes on")
    before = p.state()
    relay.cut()
    t.type_into(target, "printf 'WHILE_%s\\n' DETACHED")
    t.wait(lambda: "WHILE_DETACHED" in t.text(target), "The computer's terminal goes on")
    t.check("WHILE_DETACHED" not in p.text(target), "The phone is cut off")
    relay.open = True

    def missed():
        try:
            return "WHILE_DETACHED" in p.text(target)
        except RuntimeError:  # Its pane is back before its text.
            return False
    p.wait(missed, "The phone reconnects and gets what it missed", 15)
    t.check("session" not in p.state()["moving"], "Coming back plays no session change")
    now = p.settle(30)
    t.check(now["tab"] == before["tab"] and now["pane"] == target and p.pid(target) == shell, "It is on the same tab and shell")
    t.check(size(p) == (65, 18) and p.rect(target) == rect, "The pane keeps its place and size")

    t.say("An idle terminal sends nothing")
    calm(p)
    t.select_tab(0)
    calm(t)
    time.sleep(1)  # Let the last updates pass, then listen.
    before = relay.bytes
    time.sleep(.75)
    # The readings and a keep-alive are small; a terminal picture is not.
    t.check(relay.bytes - before < 2000, f"No terminal data crosses the network while it is idle ({relay.bytes - before} bytes)")
    times = []
    for sample in range(8):
        began = time.monotonic()
        p.type(f"printf 'LAT_%s\\n' {sample}", enter=True)
        p.wait(lambda: f"LAT_{sample}" in p.text(target), f"Probe {sample} returns", quiet=True)
        times.append((time.monotonic() - began) * 1000)
    t.check(len(times) == 8, f"Eight commands return, none lost (median {sorted(times)[4]:.0f} ms)")

    t.say("Open and close a tab on the phone")
    calm(p)
    tabs = p.order()
    p.tap("new")
    p.wait(lambda: len(p.order()) == 3 and p.state()["ready"], "New Tab opens a tab on the server")
    t.wait(lambda: len(t.order()) == 3, "The computer has it too")
    added = p.settle(30)["pane"]
    close_pane(p, added)
    p.wait(lambda: p.order() == tabs, "Closing its pane removes it")
    t.wait(lambda: t.order() == tabs, "On the computer as well")
    p.tap(p.find(f"tab-{tabs[1]}").at(.3))
    p.wait(lambda: p.state()["pane"] == target, "The phone goes back to its tab")
