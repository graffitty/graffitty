"""Not covered here: Touch to start and the floating menu, which only phone builds have."""
import json
import time

from _touch import remote_server

SETUP = {"server_config": remote_server()}
COUNT = 8


def desktops(p):
    return [w for w in p.windows() if w["desktop"]]


def servers(p, window):
    """Open the Servers page from a window, and send input to the page."""
    p.window = window
    p.action("Servers")
    page = p.wait(lambda: next((w["id"] for w in p.windows() if not w["desktop"]), None), "The Servers page opens")
    p.window = page
    p.wait(lambda: p.has("server-card-0"), "It lists the servers", quiet=True)


def card(p, index):
    """Where a server's card is, scrolled out of view or not."""
    return next(e.bounds for e in p.elements() if e.name == f"server-card-{index}")


def rows(p):
    return [card(p, i) for i in range(COUNT)]


def connected(p, index):
    """Whether a card's dot is green."""
    x, y, w, h = card(p, index)
    picture = p.capture(draw=True)
    scale = picture.width / next(w["bounds"][2] for w in p.windows() if p.window in (None, w["id"]))
    dot = picture.crop([round(n * scale) for n in (x + 80, y + 38, x + 220, y + 76)]).convert("RGB")
    return sum(g > 180 and r < 140 and b < 190 for r, g, b in dot.get_flattened_data()) > 20


def rest(p):
    """Wait for the list to stop gliding: a tap would only stop it."""
    last, since = None, time.monotonic()
    def still():
        nonlocal last, since
        if (now := rows(p)) != last:
            last, since = now, time.monotonic()
        return time.monotonic() - since > .25
    p.wait(still, "The list comes to rest", quiet=True)


def reach(p, index):
    """Swipe the list until a whole card shows."""
    left, top, width, height = p.find("server-rows").bounds
    middle = left + width / 3, top + height / 2
    for _ in range(12):
        x, y, w, h = card(p, index)
        if y >= top - 1 and y + h <= top + height + 1:
            return
        step = -140 if y > top else 140
        p.swipe((middle[0], middle[1] - step / 2), (middle[0], middle[1] + step / 2))
        p.soon(lambda: card(p, index)[1] != y, "The list follows the finger", 2)
        rest(p)
    p.need(False, f"Server {index + 1} can be reached by scrolling")


def play(t):
    remote = t.remote()
    listed = t.home / "servers.json"
    listed.write_text(json.dumps({"connections": [
        {"url": remote["url"] + (f"/list-{i}" if i else ""), "token": remote["token"],
         "name": f"Android workspace {i} with a deliberately long label"} for i in range(COUNT)]}))
    p = t.guest("phone", remote["url"], remote["token"])
    p.args = ("--touch-controls",)
    with p:
        # French is among the longest translations.
        (p.home / "config/graffitty/client.toml").write_text('language = "fr-FR"\n')
        p.args = (*p.args, f"--remote-connections={listed}")
        p.relaunch()
        phone(p)


def phone(p):
    p.wait(lambda: len(desktops(p)) == COUNT, "Eight servers connect at once, each in its window", 30)
    windows = sorted(w["id"] for w in desktops(p))
    for window in windows:
        p.window = window
        p.wait(lambda: p.state()["ready"] and not p.state()["messages"], "Its terminal is ready", quiet=True)
    servers(p, windows[-1])
    p.check(connected(p, 0), "The first server shows as connected")

    p.say("Fold and unfold: the French page fits every size")
    for width, height in ((1000, 750), (360, 780), (750, 1000), (360, 780)):
        p.ask("resize", width=width, height=height)
        p.soon(lambda: abs(p.find("server-brand").bounds[2] - width) < 1, f"The page is {width} wide", 3)
        inside = lambda name: (lambda b: b[0] >= -1 and b[0] + b[2] <= width + 1)(p.find(name).bounds)
        p.check(all(x >= -1 and x + w <= width + 1 for x, y, w, h in rows(p)), f"Every server card fits {width} x {height}")
        p.check(all(map(inside, ("connect-all", "server-rows", "add-server", "done"))), "So do the list and the buttons")
        p.shot(f"page-{width}")
    p.tap("add-server")
    p.wait(lambda: p.has("server-save"), "Add server opens the form")
    form = [e for e in p.elements() if e.path[-1].startswith("server-")]
    p.check(all(e.bounds[0] >= -1 and e.bounds[0] + e.bounds[2] <= 361 for e in form), "The French form fits the narrow page")
    p.shot("form")
    p.tap("server-back")
    p.wait(lambda: p.has("server-card-0"), "Back returns to the list")

    p.say("Scroll to the last server and disconnect it")
    left, top, width, height = p.find("server-rows").bounds
    done = p.find("done").bounds
    p.check(done[1] + done[3] <= 780 + 32 and top + height < done[1], "The buttons stay below the list")
    p.check(rows(p)[-1][1] > top + height, "The list scrolls instead of growing off the page")
    reach(p, COUNT - 1)
    p.check(connected(p, COUNT - 1), "The last server is connected")
    p.shot("bottom")
    p.tap(f"server-more-{COUNT - 1}")
    p.wait(lambda: p.has("server-disconnect"), "Its ⋯ menu opens")
    p.shot("menu")
    p.tap("server-disconnect")
    # A disconnected server's window closes, or goes back to this computer.
    p.window = windows[0]
    p.wait(lambda: not any(not w["desktop"] for w in p.windows()), "The page closes")
    servers(p, windows[0])
    p.ask("resize", width=360, height=780)
    states = []
    for index in range(COUNT):
        reach(p, index)
        states.append(connected(p, index))
    p.check(states == [True] * (COUNT - 1) + [False], f"Only the last server is disconnected ({states})")
    p.shot("disconnected")

    p.say("Tap a connected server")
    reach(p, 2)
    p.tap("server-select-2")
    # On a computer the card shows its server's window; a phone keeps the page.
    p.wait(lambda: next((w["id"] for w in p.windows() if w["active"]), None) == windows[2], "Its own window comes to the front")
    p.wait(lambda: not any(not w["desktop"] for w in p.windows()), "The page closes")
    p.window = windows[2]
    p.type("echo STILL-$((40+2))", enter=True)
    p.wait(lambda: "STILL-42" in p.text(), "It is still connected and takes typing")
