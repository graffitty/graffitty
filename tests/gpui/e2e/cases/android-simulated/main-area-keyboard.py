"""The key strip stands in for the on-screen keyboard: both shorten the main area
the same way. Not covered here: a keyboard tall enough to hide the app's own bars,
which needs a test request that sets the keyboard's height."""
import time

from _touch import apart, calm, cell, main_view, middle, pan, phone, remote_server, strip, tap_tab

SETUP = {"server_config": remote_server(), "client": "[effects]\nprofile = \"off\"\n"}


def play(t):
    t.labelled_tabs("ALPHA", "BRAVO")
    t.select_tab(0)
    pane = t.settle(30)["pane"]
    with phone(t) as p:
        p.wait(lambda: str(pane) in p.state()["panes"], "The phone shows the first tab", quiet=True)
        shell = p.pid(pane)
        font = p.state()["metadata"][str(pane)]["font_metrics"]
        t.settle(30)
        time.sleep(3.2)  # The server keeps the size for whoever used it in the last 3 seconds.
        p.tap(middle(p))
        for name, width, height in (("portrait", 480, 900), ("landscape", 1000, 620)):
            turned(t, p, pane, name, lambda: p.ask("resize", width=width, height=height))
        p.check(p.pid(pane) == shell, "The shell is the same throughout")
        p.check(p.state()["metadata"][str(pane)]["font_metrics"] == font, "So is the text size")


def same_area(t, p):
    return apart(t.state()["area"], p.state()["area"]) < 2


def size(app, pane):
    look = app.state()["panes"][str(pane)]
    return look["columns"], look["rows"]


def turned(t, p, pane, name, turn):
    """`t` is the computer and `p` the phone."""
    p.say(f"Turn the phone: {name}")
    turn()
    p.settle(30)
    height = p.state()["size"][1]
    main_view(p)
    fits(t, p, pane, name, height)
    if name == "portrait":
        compete(t, p, pane)
    calm(p)
    full, area = size(p, pane), p.state()["area"]
    p.type(f"printf '\\033[999;1HBOTTOM_%s\\n' {name}", enter=True)
    p.wait(lambda: f"BOTTOM_{name}" in p.text(pane, scrollback=True), "A line at the bottom arrives", quiet=True)
    for cycle in (1, 2):
        p.say(f"Open and close the keyboard ({name}, {cycle})")
        strip(p, True)
        top = p.find("touch-keys").bounds[1]
        fits(t, p, pane, f"{name} with keys", top)
        now = size(p, pane)
        p.check(now[1] < full[1] and now[0] == full[0], f"The terminal loses rows, not columns ({full} to {now})")
        p.check(p.state()["area"][3] < area[3] - 30, "The main area is shorter")
        p.check(abs(p.state()["view"]["scale"] - 1) < .002, "It is still Main View, not a smaller picture")
        lines = p.text(pane).split("\n")
        last = max(i for i, line in enumerate(lines) if line.strip())
        p.check(cell(p, pane, 1, last)[1] < top, "The prompt's row is above the keys")
        p.type(f"printf '%s_%s_%d\\n' KEYS {name} {cycle}", enter=True)
        p.wait(lambda: f"KEYS_{name}_{cycle}" in p.text(pane, scrollback=True), "Typing reaches the same terminal")
        p.shot(f"{name}-{cycle}")
        strip(p, False)
        p.wait(lambda: size(p, pane) == full, "Closing it brings every row back")
        fits(t, p, pane, name, height)
    p.say("Move the view, then open the keyboard")
    pan(p, 40, 30, seconds=.6)
    moved(t, p, pane, name)


def fits(t, p, pane, name, bottom):
    """The main area fills the space between the bars, for both clients."""
    p.soon(lambda: same_area(t, p), f"{name}: the server and the computer use the phone's area", 5)
    x, y, w, h = p.state()["area"]
    tab = f"tab-{p.state()['tab']}"  # A sideways phone hides its bars for the keyboard.
    bar = p.find(tab).bounds if p.has(tab) else (0, 0, 0, 0)
    p.check(y >= bar[1] + bar[3] - 4 and y + h <= bottom + 1 and x + w <= p.state()["size"][0] + 1, f"{name}: it lies between the tabs and the bottom")
    a, b, c, d = p.box(pane)
    p.check(a >= x - 3 and b >= y - 3 and a + c <= x + w + 3 and b + d <= y + h + 3, f"{name}: the whole pane fits in it")


def compete(t, p, pane):
    p.say("Another client takes the size, then the phone takes it back")
    mine = p.state()["area"]
    time.sleep(3.2)  # Now the phone has that hold.
    t.click(t.find(f"tab-{t.state()['tab']}").at(.3))
    t.wait(lambda: apart(t.state()["area"], mine) > 50, "Using the computer gives it its own size")
    p.soon(lambda: same_area(t, p), "The idle phone follows")
    theirs = t.settle(30)["area"]
    p.settle(30)
    p.check(p.state()["area"] == theirs and same_area(t, p), "It does not fight for the size")
    p.shot("followed")
    time.sleep(3.2)  # As above.
    p.tap(p.find(f"tab-{p.state()['tab']}").at(.3))
    if not p.soon(lambda: apart(p.state()["area"], mine) < 2, "A tap on the phone's tab takes the size back"):
        p.tap(middle(p))
        p.wait(lambda: apart(p.state()["area"], mine) < 2, "A tap on its terminal does")
    p.soon(lambda: same_area(t, p), "The computer follows")
    if p.state()["prefix"]:  # A tap on the open tab also starts a shortcut.
        p.keys("escape")
    main_view(p)


def moved(t, p, pane, name):
    before = p.settle(30)
    p.check(before["framing"] != "Main" or apart(p.box(pane)[:2], before["area"][:2]) > 12, "The view is away from Main View")
    places = lambda: p.box(pane)  # As painted: a sideways phone hides its tab bar for the keyboard.
    start, drift = places(), 0
    for on in (True, False):
        p.tap("floating-control-0")
        until = time.monotonic() + .8  # Watch the whole transition.
        while time.monotonic() < until:
            drift = max(drift, apart(places(), start))
        p.settle(30)
        p.check(p.has("touch-keys") == on, f"The keys {'open' if on else 'close'}")
        p.check(drift < 3, f"{name}: the picture stays in place ({drift:.1f} px)")
        p.check(p.state()["area"] == before["area"] and same_area(t, p), "The shared main area keeps its size")
        if on:
            p.shot(f"{name}-moved")
            here = p.state()["tab"]
            if not p.has(f"tab-{here}"):
                continue
            tap_tab(p, next(tab for tab in p.order() if tab != here), "Another tab opens")
            tap_tab(p, here, "The first tab opens again")
            p.settle(30)
            p.check(apart(places(), start) < 3, "Its place on screen was saved without the keyboard")
    main_view(p)
