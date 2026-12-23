"""The key strip stands in for the on-screen keyboard."""
import time
from urllib.parse import urlsplit

from _touch import KEYBOARD, calm, cell, dot, grid, main_view, middle, phone, remote_server, servers_page, straight, strip, workspace

SETUP = {"server_config": remote_server()}
REFUSED = """
[[menu.items]]
label = "View::Refused setting"
action = "SetWorldSetting"
world = "flat-2d"
setting = "nothing"
value = "Keyboard inset fixture"
"""


def play(t):
    p = phone(t)
    p.client = REFUSED
    with p:
        pane, shell = p.state()["pane"], p.pid(p.state()["pane"])
        p.allow_message("Keyboard inset fixture")
        p.type("GFT_RECONNECT_TOKEN=kept", enter=True)
        glyphs(p, pane)
        readings(t, p, pane)
        keys(p, pane)
        detach(t, p, pane, shell)


def glyphs(p, pane):
    p.say("Fit the pane, and look at the drawn letters")
    main_view(p)  # A tab's only pane fits there already.
    size, row = grid(p), 4
    def draw(text, color):
        straight(p, f"printf '\\033[2J\\033[{row};1H\\033[38;2;{color}m%s\\033[0m\\n' '{text}'")
        # The command clears its own echo, so what is left is what it drew.
        p.wait(lambda: "printf" not in p.text(pane) and text.strip() in p.text(pane), f"{text.strip() or 'An empty row'} arrives", quiet=True)
        calm(p)
        x, y = cell(p, pane, 0, row - 1)
        scale = p.state()["view"]["scale"]
        return p.pixels(p.capture(draw=True), [x - 6 * scale, y - 12 * scale, (240 if len(text) > 1 else 24) * scale, 24 * scale])
    green = draw("VISIBLE_ROW", "0;255;0")
    p.check(sum(g > 80 and g > 2 * r and g > 2 * b for r, g, b in green.get_flattened_data()) > 20, "A row below the title is drawn")
    p.shot("row")
    red = lambda picture: {i for i, (r, g, b) in enumerate(picture.get_flattened_data()) if r > 80 and r > 2 * g and r > 2 * b}
    empty, first, second = (red(draw(text, "255;0;0")) for text in (" ", "한", "글"))
    first, second = first - empty, second - empty
    p.check(min(len(first), len(second)) >= 8 and len(first ^ second) >= 4,
            f"한 and 글 are drawn, each with its own shape ({len(first)} and {len(second)} pixels, {len(first ^ second)} differ)")
    p.check(grid(p) == size, "The terminal keeps its size")
    main_view(p)


def readings(t, p, pane):
    p.say("The server's CPU and memory")
    # Files start and stop the busy program, so nothing but the reading changes on the phone.
    go, stop = t.home / "go", t.home / "stop"
    straight(p, f"clear; while [ ! -e {go} ]; do sleep .2; done; while [ ! -e {stop} ]; do :; done")
    calm(p)
    p.action("Overview")
    p.settle(30)
    x, y, w, h = p.box(pane)
    label = [x, y - 60, 90, 54]
    p.soon(lambda: sum(min(c) > 150 for c in p.pixels(p.capture(draw=True), label).get_flattened_data()) > 60, "The label above the pane shows them", 12)
    idle = p.capture(draw=True)
    cpu = [x + 24, y - 42, 60, 18]  # The middle one of its three lines.
    moved = lambda: p.changed(idle, cpu, p.capture(draw=True), by=40)
    p.shot("idle")
    go.touch()
    p.soon(lambda: moved() > .001, "The CPU reading changes when a program keeps the CPU busy", 12)
    p.check(p.box(pane) == [x, y, w, h], "The picture itself did not move")
    p.shot("busy")
    stop.touch()
    p.soon(lambda: moved() < .0003, "It drops back when it stops", 15)
    p.shot("stopped")
    main_view(p)


def keys(p, pane):
    p.say("The keyboard shortens the terminal")
    time.sleep(3.2)  # The server keeps the size for the computer, which typed last, for 3 seconds.
    p.tap(middle(p))
    size = grid(p)
    strip(p, True)
    top = p.find("touch-keys").bounds[1]
    area = p.state()["area"]
    p.check(area[1] + area[3] <= top + 1, "The workspace ends above the keys")
    p.soon(lambda: grid(p) != size, "The terminal changes its size")
    now = grid(p)
    p.check(now[1] < size[1] and now[0] == size[0], f"The terminal loses rows, not columns ({size} to {now})")
    lines = p.text(pane).split("\n")
    prompt = cell(p, pane, 1, max(i for i, line in enumerate(lines) if line.strip()))[1]
    p.check(area[1] < prompt < top, "The prompt is between the tabs and the keys")
    p.menu("Refused setting")
    p.wait(lambda: p.has("dismiss-messages"), "The Messages panel opens")
    p.settle(30)
    p.check(p.find("dismiss-messages").at()[1] < top, "Dismiss is above the keys")
    p.shot("message")
    p.tap("dismiss-messages")
    p.wait(lambda: not p.has("dismiss-messages"), "A tap dismisses the message")
    p.settle(30)
    p.action("Info")
    p.wait(lambda: p.has("about-text"), "About opens")
    p.shot("about")
    p.tap("close-log")
    p.wait(lambda: not p.has("about-text"), "Its OK can be tapped")
    p.settle(30)
    if p.has("touch-keys"):
        p.tap(KEYBOARD)
        p.wait(lambda: not p.has("touch-keys"), "The keys close", quiet=True)
    p.wait(lambda: grid(p) == size, "Every row is back")


def detach(t, p, pane, shell):
    p.say("Disconnect the only server")
    servers_page(p)
    p.tap("server-more-0")
    p.wait(lambda: p.has("server-disconnect"), "The card's menu opens")
    p.tap("server-disconnect")
    # A computer's window returns to its own workspace; a phone's shows the list.
    workspace(p)
    p.wait(lambda: p.state()["ready"] and p.pid(p.state()["pane"]) != shell, "The window leaves the server")
    servers_page(p)
    p.check(dot(p, 0) == "grey", "The server stays in the list, not connected")
    p.shot("disconnected")
    p.tap("add-server")
    p.wait(lambda: p.has("server-save"), "Add server opens the form")
    p.tap("server-back")
    p.wait(lambda: p.has("server-card-0") and not p.has("server-save"), "Back returns to the list")
    p.say("Connect again through the form")
    remote = urlsplit(t.remote()["url"])
    p.tap("add-server")
    p.wait(lambda: p.has("server-field-2"), "Add server opens the form again")
    p.tap("server-field-2")
    p.type(f"ws://127.0.0.1:{remote.port}")
    p.tap("server-field-3")
    p.type(t.remote()["token"])
    p.shot("form")
    p.tap("server-save")
    workspace(p, "Signing in closes the form")
    p.wait(lambda: str(pane) in p.state()["panes"] and p.pid(pane) == shell, "The same terminal is there", 20)
    p.type("printf 'RECONNECTED_%s\\n' \"$GFT_RECONNECT_TOKEN\"", enter=True)
    p.wait(lambda: "RECONNECTED_kept" in p.text(pane), "Its shell kept the variable and takes typing")
