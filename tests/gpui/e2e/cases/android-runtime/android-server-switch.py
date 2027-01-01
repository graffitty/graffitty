"""Going to another server from the Sessions list: the screen changes with the session
transition, the panels keep their sizes, and a message shows its text until dismissed.

Not covered: the swipe itself, which `android-multiserver` covers. Here it only carries
the panel sizes over."""
import runpy
import time
from pathlib import Path

from _dock import panel, row, widen
from _phone import SERVERS, choose
from _touch import Finger

folder = Path(__file__).parent
form, desktops = (runpy.run_path(str(folder / "android-lifecycle.py"))[k] for k in ("form", "desktops"))
Computer, here, swipe, lift = (runpy.run_path(str(folder / "android-multiserver.py"))[k] for k in ("Computer", "here", "swipe", "lift"))
refused = runpy.run_path(str(folder.parent / "android-simulated/messages-copy.py"))["SETUP"]["client"]
SETUP = {"connect": False, "client": refused + '[effects]\nprofile = "world"\n'}
TIMEOUT = 400


def play(t):
    computers = [Computer(t, "Alpha", t.server)]
    try:
        computers.append(Computer(t, "Bravo"))
        t.sign_in("Alpha", url=computers[0].url)
        steps(t, *computers)
    finally:
        for computer in computers:
            computer.close()


def edge(t):
    return t.find("dock-sidebar-edge-0").bounds[0]


def grow(t, by):
    """Drag the top edge of the Messages panel up by `by` points."""
    top = t.find("message-history").bounds[1]
    edges = [e for e in t.elements() if e.name.startswith("dock-row-edge-")]
    x, y = min(edges, key=lambda e: abs(e.at(.5, .5)[1] - top)).at(.25, .5)
    Finger(t, (x, y)).to((x, y - by)).lift()
    t.settle()


def tall(t):
    return t.find("message-history").bounds[3]


def ink(t, area=None, picture=None):
    """How many pixels of the Messages text are drawn, in its light red."""
    data = t.pixels(picture or t.capture(), area or t.find("message-history").visible).get_flattened_data()
    return sum(p[0] > 180 and p[0] > p[1] + 15 for p in data)


def steps(t, alpha, bravo):
    shells = [here(t)]
    with t.guest("bravo-first", bravo.remote["url"], bravo.remote["token"]) as guest:
        guest.wait(lambda: guest.state()["ready"], "Bravo has its first terminal", 30)
    choose(t, SERVERS)
    t.wait(lambda: t.has("add-server"), "The server list opens", quiet=True)
    t.settle_page()
    t.tap("add-server")
    form(t, {0: "Bravo", 2: bravo.url, 3: bravo.remote["token"]})
    t.wait(lambda: desktops(t) == 2 and not t.has("server-card-0") and t.state()["ready"], "Bravo opens", 60)
    t.settle(30)
    shells.append(here(t))

    def go(index):
        """Tap the server's session, and see the transition it starts."""
        port = str((alpha, bravo)[index].relay.port)
        keys = [key for key, _ in t.state()["hits"]["panels"][f"script-panel-{panel(t, 'sessions')}"]["hits"]]
        x, y, w, h = row(t, "sessions", next(k for k in keys if k.startswith("session-") and port in k))
        t.tap((x + min(w * .4, 40), y + h / 2))
        name = ("Alpha", "Bravo")[index]
        t.wait(lambda: here(t) == shells[index] and "session" in t.state()["moving"], f"{name} arrives with the session transition", 5)
        picture = t.capture()
        t.shot(f"to-{name.lower()}")
        t.wait(lambda: "session" not in t.state()["moving"], "The transition ends", 10, quiet=True)
        t.settle(30)
        return picture

    t.say("Widen the side list on Bravo, then go to Alpha")
    widen(t, 150)
    wide = edge(t)
    go(0)
    t.check(abs(edge(t) - wide) < 1, f"Alpha's side list has the same width ({edge(t):.0f} and {wide:.0f} points)")
    t.say("Make it narrow on Alpha, then swipe to Bravo and back")
    widen(t, -60)
    narrow = edge(t)
    t.check(narrow < wide - 30, "It is narrower")
    width = t.state()["size"][0]
    for way in (-1, 1):
        if here(t) == shells[0]:
            lift(t, swipe(t, way * .35 * width))
    t.need(here(t) == shells[1], "Three fingers go to Bravo")
    t.check(abs(edge(t) - narrow) < 1, "Bravo's side list is as narrow")

    t.say("A message shows its text on either server")
    t.allow_message("Clipboard 한글 test")
    t.menu("Refused setting")
    t.wait(lambda: t.has("message-history"), "The Messages panel opens")
    t.settle(30)
    t.shot("message")
    t.check(ink(t) > 500, f"Its text is drawn before anyone touches it ({ink(t)} pixels)")
    before = tall(t)
    grow(t, 60)
    height = tall(t)
    t.check(height > before + 30, f"The panel is taller ({before:.0f} to {height:.0f} points)")
    go(0)
    t.check(abs(tall(t) - height) < 1, f"Alpha's is as tall ({tall(t):.0f} points)")
    t.check(t.has("message-history") and ink(t) > 500, "Alpha shows it too")
    area = t.find("message-history").visible
    t.tap("dismiss-messages")
    t.wait(lambda: not t.has("message-history"), "Dismiss closes it")
    seen = ink(t, area, go(1))
    t.check(seen < 20, f"The transition starts from Alpha's screen, not from Bravo's old one ({seen} pixels of its text)")
    time.sleep(.5)
    t.check(not t.has("message-history"), "It is gone from Bravo as well")
