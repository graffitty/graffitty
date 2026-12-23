"""Eight servers in the phone's own list: scroll it, disconnect the last, keep the first.

All eight are one private server under different addresses. The first is added with
the keyboard; the test connection types the others, which are only setup.
Not covered: a foldable's two widths. Turning the phone stands in for them."""
import runpy
import time
from pathlib import Path

from harness import Test
from _phone import SERVERS, choose
from _touch import released, remote_server, straight

SETUP = {"connect": False, "server_config": remote_server(), "client": 'language = "fr-FR"\n'}
TIMEOUT = 480
NAME = "Android workspace {} with a deliberately long label"
shared = runpy.run_path(str(Path(__file__).parents[1] / "android-simulated/connections-scroll.py"))
COUNT, connected, reach, rows = (shared[name] for name in ("COUNT", "connected", "reach", "rows"))


def desktops(t):
    return sum(w["desktop"] for w in t.windows())


def servers(t):
    """Open the server list with the floating menu."""
    choose(t, SERVERS)
    t.wait(lambda: t.has("add-server"), "The server list opens", quiet=True)
    t.settle_page()


def add(t, index):
    remote = t.remote()
    servers(t)
    t.tap("add-server")
    t.wait(lambda: t.has("server-field-2") and t.keyboard(), "The form opens", quiet=True)
    t.settle_page()
    for field, text in ((0, NAME.format(index)), (2, f"{remote['url']}/list-{index}"), (3, remote["token"])):
        t.reveal(f"server-field-{field}", "server-form")
        t.fill(f"server-field-{field}", "")
        Test.type(t, text)
    t.tap("server-save")
    t.wait(lambda: desktops(t) == index + 1 and not t.has("server-card-0") and t.state()["ready"], f"Server {index + 1} connects", 60)


def fits(t, names, what):
    width = t.windows()[0]["bounds"][2]
    boxes = [e.bounds for e in t.elements() if e.name in names]
    t.check(len(boxes) == len(names) and all(x >= -1 and x + w <= width + 1 for x, y, w, h in boxes), what)


def play(t):
    t.sign_in(NAME.format(0))
    pane = t.state()["pane"]
    shell = t.pid(pane)
    t.say("Setup: seven more servers")
    for index in range(1, COUNT):
        add(t, index)
    servers(t)
    t.wait(lambda: len([e for e in t.elements() if e.name.startswith("server-card-")]) == COUNT, "All eight are in the list")
    t.wait(lambda: connected(t, 0), "The first server shows as connected", 20)

    for name, turn in (("upright", 0), ("sideways", 1), ("upright again", 0)):
        t.say(f"The French page, {name}")
        t.rotate(turn)
        t.settle_page()
        fits(t, [f"server-card-{i}" for i in range(COUNT)], "Every server card fits the width")
        fits(t, ["connect-all", "server-rows", "add-server"], "So do the list and the buttons")
        t.shot(name.replace(" ", "-"))
    t.tap("add-server")
    t.wait(lambda: t.has("server-save"), "Add server opens the form")
    t.settle_page()
    names = {e.name for e in t.elements() if e.name.startswith("server-")}
    fits(t, names, f"The French form fits the width ({len(names)} parts)")
    t.shot("form")
    if t.keyboard():
        t.key("BACK")
        t.wait(lambda: not t.keyboard(), "The keyboard closes", quiet=True)
        t.settle_page()
    t.reveal("server-back", "server-form")
    t.tap("server-back")
    t.wait(lambda: t.has("server-card-0") and not t.has("server-save"), "Back returns to the list")
    t.settle_page()

    t.say("Scroll to the last server and disconnect it")
    left, top, width, height = t.find("server-rows").bounds
    button = t.find("add-server").bounds
    t.check(button[1] >= top + height - 1 or button[1] + button[3] <= top + 1, "The buttons are outside the list")
    t.check(rows(t)[-1][1] > top + height, "The list scrolls instead of growing off the page")
    reach(t, COUNT - 1)
    t.check(connected(t, COUNT - 1), "The last server is connected")
    t.shot("bottom")
    t.tap(f"server-more-{COUNT - 1}")
    t.wait(lambda: t.has("server-disconnect"), "Its ⋯ menu opens")
    t.shot("menu")
    t.tap("server-disconnect")
    t.wait(lambda: desktops(t) == COUNT - 1, "One workspace fewer is open")
    t.settle_page()
    states = []
    for index in range(COUNT):
        reach(t, index)
        states.append(connected(t, index))
    t.check(states == [True] * (COUNT - 1) + [False], f"Only the last server is disconnected ({states})")
    t.shot("disconnected")

    t.say("Go back to the first server")
    reach(t, 0)
    t.tap("server-select-0")
    time.sleep(1)
    t.check(t.has("server-card-0") and connected(t, 0), "Tapping a connected card keeps its connection and the page")
    t.enter()  # Only the logo opens a workspace on a phone.
    t.check(t.pid(pane) == shell, "Its first shell is the same")
    straight(t, "echo STILL-$((40+2))")
    t.wait(lambda: "STILL-42" in t.text(pane), "It is still connected and takes typing")
    released(t, pane)
