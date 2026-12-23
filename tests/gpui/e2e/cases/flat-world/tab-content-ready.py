"""A tab switch waits for the destination's terminals. The test's own server is
stopped for a moment to hold them back, so output that reaches the old tab
while the app waits cannot be tested here. Session switches have cases of their
own; that terminals are released afterwards is internal."""
import time

from _camera import STILL, Film, landing
from _pictures import GREEN, MAGENTA, Spot, block, crop, from_here, off, server_held

SETUP = {"client": STILL}
HELD = 1.0  # Longer than the switch itself, and than a prompt answer.


def play(t):
    t.open_tabs(2)
    tabs = t.order()
    shells = [t.tab_panes(tab)[0] for tab in tabs]
    for tab, color in ((1, GREEN), (0, MAGENTA)):
        t.select_tab(tab) if t.state()["tab"] != tabs[tab] else None
        t.set_physics(False)
        t.type(block(6, 10, 6, 30, color), enter=True)

    def waits(label, act, color):
        """`act` with the server held: the old view stays, then the switch
        starts from its beginning with `color` painted in the arriving tab."""
        t.settle(20)
        before, view = t.capture(draw=True), t.state()["view"]
        area = t.state()["area"]
        with server_held(t):
            act()  # The hold is in real time; only the switch after it is slowed.
            begun = time.monotonic()
            t.move((area[0] + area[2] * .8, area[1] + area[3] * .8))
            pictures = []
            while time.monotonic() - begun < HELD:
                pictures.append(t.capture(draw=True))
                time.sleep(.05)
        with t.slow_motion():
            begun, frames = time.monotonic(), []
            while True:
                state = t.state()
                frames.append((time.monotonic() - begun, t.capture(draw=True)))
                if not state["moving"] and state["tab"] != view["tab"] and frames[-1][0] > .3:
                    break
                if frames[-1][0] > 8:
                    t.need(False, f"{label}: the switch ends")
        old = Spot(t, before, MAGENTA if color == GREEN else GREEN)
        other = MAGENTA if color == GREEN else GREEN
        held = [Spot(t, p, other) for p in pictures]
        t.check(all(s.box and abs(s.x - old.x) < 1 and abs(s.y - old.y) < 1 and abs(s.width - old.width) < 1 and s.bright > old.bright * .95 for s in held),
                f"{label}: the old view stays, still and clear, while the terminals load ({len(held)} pictures)")
        t.check(not any(Spot(t, p, color).box for p in pictures), f"{label}: the new tab does not show early")
        pictures[-1].convert("RGB").save(t.folder / f"{name}-{label.split()[0].lower()}-waiting.png")
        t.shots.append(f"{name}-{label.split()[0].lower()}-waiting.png")
        end = Spot(t, t.capture(draw=True), color)
        t.need(end.box, f"{label}: the new tab shows its text")
        arriving = [(at, s) for at, p in frames if (s := Spot(t, p, color)).box and s.bright > 12]
        way = [(at, s) for at, s in arriving if abs(s.width / end.width - 1) > .02]
        t.check(len(way) >= 2, f"{label}: the switch is animated after the wait ({len(way)} pictures)")
        t.check(way and way[0][1].bright < end.bright * .75, f"{label}: it starts from its beginning (brightness {way[0][1].bright if way else 0} of {end.bright})")
        empty = [at for at, p in frames if not Spot(t, p, color).box and not Spot(t, p, other).box]
        t.check(not empty, f"{label}: no empty tab is ever painted")
        return frames

    for name in ("flat-3d", "flat-2d"):
        t.say(f"{name}: switch while the terminals cannot load")
        for tab in (1, 0):
            t.select_tab(tab) if t.state()["tab"] != tabs[tab] else None
            t.set_world(name)
        waits("Switch", lambda: t.click(t.find(f"tab-{tabs[1]}").at(.3)), GREEN)

        t.say(f"{name}: change your mind while the app waits")
        t.select_tab(0)
        t.settle(20)
        before = Spot(t, t.capture(draw=True), MAGENTA)
        with server_held(t):
            t.click(t.find(f"tab-{tabs[1]}").at(.3))
            t.capture(draw=True)
            t.click(t.find(f"tab-{tabs[0]}").at(.3))
            t.capture(draw=True)
        t.wait(lambda: t.state()["tab"] == tabs[0] and not t.state()["moving"], "The first tab is back")
        t.settle(20)
        after = Spot(t, t.capture(draw=True), MAGENTA)
        t.check(after.box and abs(after.x - before.x) < 1 and abs(after.width - before.width) < 1, "It is where it was")
        t.keys("escape") if t.state()["prefix"] else None
        t.type("echo BACK_$((40+2))", enter=True)
        t.soon(lambda: "BACK_42" in t.text(shells[0]), "Its terminal is live")
        t.type(block(6, 10, 6, 30, MAGENTA), enter=True)

        t.say(f"{name}: close the selected tab while the terminals cannot load")
        t.keys("cmd+t")
        t.wait(lambda: len(t.order()) == 3, "A third tab opens")
        extra = t.state()["tab"]
        t.set_world(name)
        t.settle(20)
        t.type(block(6, 10, 6, 30, GREEN), enter=True)
        t.wait(lambda: Spot(t, t.capture(), GREEN).box, "It shows its block")
        t.move(t.find(f"tab-{extra}").at(.3))
        t.settle(20)
        # Whichever tab the close reveals has its block in magenta.
        t.select_tab(t.order().index(tabs[1]))
        t.type(block(6, 10, 6, 30, MAGENTA), enter=True)
        t.select_tab(t.order().index(extra))
        t.move(t.find(f"close-tab-{extra}"))
        waits("Close", lambda: t.click(t.find(f"close-tab-{extra}")), MAGENTA)
        t.check(sorted(t.order()) == sorted(tabs) and t.state()["tab"] in tabs, "Only that tab is closed, and another is open")
        t.select_tab(t.order().index(tabs[1])) if t.state()["tab"] != tabs[1] else None
        t.type(block(6, 10, 6, 30, GREEN), enter=True)

        t.say(f"{name}: create a tab while the server cannot answer")
        t.select_tab(0) if t.state()["tab"] != tabs[0] else None
        t.settle(20)
        before = Spot(t, t.capture(draw=True), MAGENTA)
        with server_held(t):
            t.keys("cmd+t")
            begun, held = time.monotonic(), []
            while time.monotonic() - begun < HELD:
                held.append(Spot(t, t.capture(draw=True), MAGENTA))
        t.check(all(s.box and abs(s.x - before.x) < 1 and abs(s.width - before.width) < 1 for s in held), f"Create: the old view stays meanwhile ({len(held)} pictures)")
        t.wait(lambda: len(t.order()) == 3 and t.state()["tab"] not in tabs and not t.state()["moving"], "The new tab arrives")
        t.settle(20)
        t.type("exit", enter=True)
        t.wait(lambda: len(t.order()) == 2, "It closes")
        t.settle(20)

        t.say(f"{name}: both tabs go on printing during the switch")
        loop = ("; while :; do printf '\\033[16;11H\\033[48;2;{0}m%30s\\033[0m' ''; sleep .06; printf '\\033[16;11H%30s' ''; sleep .06; done")
        for tab, color in ((1, GREEN), (0, MAGENTA)):
            t.select_tab(tab) if t.state()["tab"] != tabs[tab] else None
            t.type(block(6, 10, 6, 30, color) + loop.format(color), enter=True)
        shapes = {MAGENTA: [], GREEN: []}
        for _ in range(10):
            t.select_tab(0) if t.state()["tab"] != tabs[0] else None
            made = steady_film(t, tabs[1], [n * .05 for n in range(8)])
            for picture, flying in zip(made.pictures, made.flying):
                for color, found in shapes.items():
                    s = Spot(t, picture, color)
                    if flying and s.box and s.bright > 40:
                        found.append(s.height / s.width)
            if all(len(found) > 3 and max(found) > min(found) * 1.3 for found in shapes.values()):
                break
        for color, label in ((MAGENTA, "leaving"), (GREEN, "arriving")):
            found = shapes[color]
            t.check(len(found) > 3 and max(found) > min(found) * 1.3, f"The {label} tab shows new output on its way ({len(found)} pictures)")
        for tab in (0, 1):
            t.select_tab(tab) if t.state()["tab"] != tabs[tab] else None
            t.keys("ctrl+c")
            t.type(block(6, 10, 6, 30, (MAGENTA, GREEN)[tab]), enter=True)

        t.say(f"{name}: type during the switch")
        t.select_tab(0)
        t.settle(20)
        t.click(t.find(f"tab-{tabs[1]}").at(.3))
        t.type("echo MID_$((40+2))", enter=True)
        t.settle(20)
        t.soon(lambda: "MID_42" in t.text(shells[1]), "The text reaches the arriving tab")
        t.select_tab(0)
        t.settle(20)
        t.check("MID_" not in t.text(shells[0]), "None of it reaches the leaving tab")

        t.select_tab(1)
        t.say(f"{name}: a pane beyond the edge of the old view lands exactly")
        t.set_tiling(False)
        x, y, w, h = t.state()["area"]
        from_here(t)
        t.place(shells[1], x + w * .55, y + h * .5, w * .4, h * .45)
        t.type(block(3, 4, 6, 20, GREEN), enter=True)
        t.settle(20)
        t.select_tab(0)
        t.move((x + 40, y + 60))
        t.pinch(1.8)
        t.settle(20)
        shift = lambda f: (lambda a, b: max(abs(a.x - b.x), abs(a.y - b.y), abs(a.width - b.width), abs(a.height - b.height)) if a.box else 99)(Spot(t, f.pictures[-1], GREEN), Spot(t, f.landed, GREEN))
        f = landing(t, tabs[1], (), lambda f: shift(f) < 1)
        t.check(shift(f) < 1, f"Its text does not move as the switch lands ({shift(f):.2f} points)")
        spot = crop(t, f.landed, t.find(f"terminal-surface-{shells[1]}").visible)
        t.check(off(crop(t, f.pictures[-1], t.find(f"terminal-surface-{shells[1]}").visible), spot) < .012, "Its pixels stay the same")
        t.set_tiling(True)
        t.select_tab(0)
        t.action("FitToMainView")
        t.settle(20)
        t.select_tab(1)
        t.type(block(6, 10, 6, 30, GREEN), enter=True)
        t.select_tab(0)


def steady_film(t, tab, moments):
    """A `Film` of tabs that never stop printing, so nothing settles."""
    settle = t.settle

    def rest(*args):
        t.wait(lambda: not t.state()["moving"], "The switch ends", quiet=True)
        return t.state()
    t.settle = rest
    try:
        return Film(t, tab, moments)
    finally:
        t.settle = settle
