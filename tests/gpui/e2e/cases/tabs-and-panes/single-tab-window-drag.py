"""Dragging a window's only tab moves the window, and can still join another window."""
import re
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parents[1] / "sessions"))
from _apps import App, sessions  # noqa: E402

SETUP = {"client": '[effects]\nprofile = "off"\n'}


class Desk:
    """Windows on one screen, and a pointer in its coordinates."""
    def __init__(self, t):
        self.t = t

    def windows(self):
        return {w["id"]: w["bounds"] for w in self.t.windows() if w["desktop"] and w["shown"]}

    def state(self, window):
        return self.t.ask("state", window=window)

    def titles(self, window):
        now = self.state(window)
        return [now["titles"][str(n)] for n in now["layout"]["order"]]

    def on_screen(self, window, point):
        x, y = self.windows()[window][:2]
        return x + point[0], y + point[1]

    def lift(self, window):
        """Press the only tab of a window; returns where that is on screen."""
        t = self.t
        t.window = window
        t.ask("activate")
        tab = self.state(window)["tab"]
        t.move(t.find(f"tab-{tab}").at(.3))
        t.press()
        self.grip, self.lifted = t.at, self.on_screen(window, t.at)
        return self.lifted

    def to(self, x, y, seconds=.5, follows=True):
        """Glide to a screen point. A window that `follows` moves beneath the
        pointer, a moment after each event: macOS moves it in a task of its own.
        The next event is aimed from where it then is, as a real one would be."""
        t = self.t
        start, begun, steps = self.on_screen(t.window, t.at), time.monotonic(), max(6, int(seconds * 40))
        for i in range(1, steps + 1):
            origin = self.windows()[t.window][:2]
            t._show(*(a + (b - a) * i / steps - o for a, b, o in zip(start, (x, y), origin)))
            t.send({"type": "move", "x": t.at[0], "y": t.at[1], "button": "left"})
            self.point = tuple(a + (b - a) * i / steps for a, b in zip(start, (x, y)))
            if follows and max(abs(p - q) for p, q in zip(self.point, self.lifted)) > 12:
                late = time.monotonic() + 1
                while not self.grip_kept(t.window) and time.monotonic() < late:
                    pass
            time.sleep(max(0, begun + seconds * i / steps - time.monotonic()))
        # The window moved after the last event: the pointer is on its tab again.
        t._show(*(p - o for p, o in zip((x, y), self.windows()[t.window][:2])))

    def over(self, window, tab, at):
        """Hold what is carried over another window's tab. That window makes
        room for a new tab there, so follow the tab to where it goes."""
        t, carried = self.t, self.t.window
        t.window = window
        self.last = start = t.find(f"tab-{tab}").bounds
        t.window = carried
        self.to(*at, 1)
        t.window = window
        def resting():
            last, self.last = self.last, t.find(f"tab-{tab}").bounds
            return self.last == last != start
        t.wait(resting, "It makes room for a tab", quiet=True)
        place = self.on_screen(window, t.find(f"tab-{tab}").at())
        t.window = carried
        self.to(*place, .3)

    def grip_kept(self, window):
        x, y = self.on_screen(window, self.grip)
        return abs(x - self.point[0]) <= 1 and abs(y - self.point[1]) <= 1


def into_charlie(t):
    """Open a tab of the other window by holding over it, and join that one."""
    desk = Desk(t)
    t.labelled_tabs("ALPHA")
    a, alpha = t.windows()[0]["id"], t.state()["pane"]
    t.run("echo KEPT-$((40+2))", alpha, "KEPT-42")
    t.action("NewWindow")
    t.wait(lambda: len(desk.windows()) == 2, "Another window opens", quiet=True)
    b = next(w for w in desk.windows() if w != a)
    t.window = b
    t.wait(lambda: t.state()["ready"], "It has a terminal", quiet=True)
    t.settle()
    t.type('"$GRAFFITTY_BIN" pane rename BRAVO; clear', enter=True)
    t.open_tabs(2)
    t.type('"$GRAFFITTY_BIN" pane rename CHARLIE; clear', enter=True)
    t.wait(lambda: desk.titles(b) == ["BRAVO", "CHARLIE"], "It has BRAVO and CHARLIE", quiet=True)
    t.select_tab(0)
    bravo, charlie = t.order()
    (one,), (two,) = t.tab_panes(bravo), t.tab_panes(charlie)
    t.window = a
    pids = {alpha: t.pid(alpha)}
    t.ask("activate")
    t.window = b
    pids.update({p: t.pid(p) for p in (one, two)})
    was, its = t.settle(), t.state()["workspace"]
    area = was["area"]
    on_tab = desk.on_screen(b, t.find(f"tab-slot-{charlie}").at())
    content = desk.on_screen(b, (area[0] + area[2] * .6, area[1] + area[3] * .6))

    t.say("Carry ALPHA, with one pane, over CHARLIE's tab, and drop it in CHARLIE")
    desk.lift(a)
    desk.over(b, charlie, on_tab)
    t.wait(lambda: desk.state(b)["tab"] == charlie, "CHARLIE opens", 4)
    t.window = b
    rest = t.capture()
    t.window = a
    desk.to(*content, .8)
    t.soon(lambda: changed_in(t, b, rest, area) > .15, "CHARLIE shows where ALPHA would go")
    t.check(set(desk.windows()) == {a, b} and desk.grip_kept(a), "Until the drop, both windows are there and ALPHA's follows")
    t.window = b
    t.shot("into-charlie")
    t.window = a
    t.release()
    counts = set()
    def joined():
        counts.add(len(desk.windows()))
        return list(desk.windows()) == [b] and set(desk.state(b)["metadata"]) == {str(p) for p in pids}
    t.wait(joined, "It joins, and its emptied window closes", 15)
    t.check(counts <= {1, 2}, "No other window appears")
    t.window = b
    now = t.settle()
    t.check(sorted(t.tab_panes(charlie)) == sorted((two, alpha)), "ALPHA's pane is beside CHARLIE's own")
    t.check(t.order() == [bravo, charlie] and t.tab_panes(bravo) == [one], "BRAVO is unchanged, and no tab ALPHA is left")
    t.check(now["tab"] == charlie, "CHARLIE is shown")
    t.check({p: t.pid(p) for p in pids} == pids and "KEPT-42" in t.text(alpha), "Every shell and its text live on")
    for pane in (two, alpha):
        t.click(t.find(f"pane-header-{pane}").at(.2))
        t.run(f"echo IN{pane}-$((40+2))", pane, f"IN{pane}-42")
    t.check(f"IN{two}-42" not in t.text(alpha), "Each gets only its own text")
    t.check([row["id"] for row in sessions(t).values()] == [its], "Only the second window's session is left")
    t.shot("joined-charlie")


def play(t):
    windows(t)
    with App(t, "charlie", client=SETUP["client"]) as app:
        into_charlie(app)


def windows(t):
    desk = Desk(t)
    t.labelled_tabs("ALPHA")
    a = t.windows()[0]["id"]
    alpha = t.state()["pane"]
    tab, home = t.state()["tab"], t.state()["workspace"]
    pids = {alpha: t.pid(alpha)}
    t.run("echo KEPT-$((40+2))", alpha, "KEPT-42")

    def untouched(window=a, shown=("ALPHA",)):
        now = desk.state(window)
        t.check(desk.titles(window) == list(shown) and now["workspace"] == home and
                all(now["metadata"][str(p)]["pid"] == pid for p, pid in pids.items()), "It keeps its tab, session and shells")

    def types(window, pane, word):
        t.window = window
        t.ask("activate")
        if desk.state(window)["pane"] != pane:
            t.click(t.find(f"pane-header-{pane}").at(.2))
        t.run(f"echo {word}-$((40+2))", pane, f"{word}-42")

    t.say("Click the only tab, then drag it by less than the threshold")
    before = desk.windows()
    t.click(f"tab-{tab}")
    t.keys("escape") if t.state()["prefix"] else None
    x, y = desk.lift(a)
    desk.to(x + 1, y, .1)
    t.release()
    t.keys("escape") if t.state()["prefix"] else None
    t.check(desk.windows() == before, "The window stays, and none is added")

    def carry(label, *stops):
        x, y = desk.lift(a)
        start, size = desk.windows()[a], desk.windows()[a][2:]
        for dx, dy in stops:
            desk.to(x + dx, y + dy)
            now = desk.windows()
            t.check(list(now) == [a] and now[a][:2] != start[:2] and now[a][2:] == size and desk.grip_kept(a),
                    f"{label}: the same window follows the pointer by {dx}, {dy}")
        held = desk.windows()[a]
        t.release()
        t.settle()
        t.check(desk.windows() == {a: held}, "It stays where it is dropped")
        untouched()
    t.say("Drag the only tab sideways, down, diagonally and beyond the old window")
    carry("One pane", (120, 0), (120, 90), (-60, 160), (300, 500))
    carry("Back", (-300, -500))
    t.say("The same with two panes in the tab")
    second = t.split(alpha)
    pids[second] = t.pid(second)
    t.click(t.find(f"pane-header-{alpha}").at(.2))
    places = t.settle()["rects"]
    carry("Two panes", (90, 70))
    t.check(t.state()["rects"] == places, "The panes keep their layout")

    t.say("Open a second window with the tabs BRAVO and CHARLIE")
    t.action("NewWindow")
    t.wait(lambda: len(desk.windows()) == 2, "A second window opens")
    b = next(w for w in desk.windows() if w != a)
    t.window = b
    t.wait(lambda: t.state()["ready"], "It has a terminal", quiet=True)
    t.settle()
    its = t.state()["workspace"]
    t.check(re.fullmatch(r"\$\d+", its) and its != home, f"It has a session of its own ({its})")
    t.type('"$GRAFFITTY_BIN" pane rename BRAVO; clear', enter=True)
    t.open_tabs(2)
    t.type('"$GRAFFITTY_BIN" pane rename CHARLIE; clear', enter=True)
    t.wait(lambda: desk.titles(b) == ["BRAVO", "CHARLIE"], "It has BRAVO and CHARLIE")
    t.select_tab(0)
    bravo, charlie = t.order()
    others = {p: t.pid(p) for tab in (bravo, charlie) for p in t.tab_panes(tab)}
    t.settle()
    # As it is shown behind another window: its own title and cursor.
    t.window = a
    t.ask("activate")
    t.wait(lambda: desk.state(a)["ready"], "The first window is in front", quiet=True)
    t.window = b
    area, rest = t.state()["area"], t.capture()
    on_tab = desk.on_screen(b, t.find(f"tab-slot-{charlie}").at())
    content = desk.on_screen(b, (area[0] + area[2] * .6, area[1] + area[3] * .6))
    covered = lambda: changed_in(t, b, rest, area)

    t.say("Carry the window over CHARLIE's tab, into the content and away")
    desk.lift(a)
    desk.over(b, charlie, on_tab)
    t.soon(lambda: desk.state(b)["tab"] == charlie, "Holding over CHARLIE's tab opens it", 4)
    t.soon(lambda: len(desk.windows()) == 2 and desk.grip_kept(a), "The carried window is still the first one")
    desk.to(*content)
    t.soon(lambda: covered() > .15, "A preview covers the part of the content it would take")
    t.shot("join-preview")
    away = desk.windows()[b][0] - 700, desk.windows()[b][1] - 500
    desk.to(*away, .8)
    t.shot("carried-away")
    t.release()
    t.soon(lambda: desk.state(b)["tab"] == bravo and covered() < .02, "Dropped away from it, the preview is gone and BRAVO is back")
    t.settle()
    t.check(set(desk.windows()) == {a, b} and desk.titles(b) == ["BRAVO", "CHARLIE"], "Dropped there, nothing is joined")
    untouched()

    t.say("Preview again, then press Escape")
    desk.lift(a)
    desk.to(*content, 1)
    t.soon(lambda: covered() > .15, "The preview is back")
    t.keys("escape")
    t.soon(lambda: covered() < .02, "Escape removes the preview")
    t.release()
    t.settle()
    t.check(set(desk.windows()) == {a, b} and desk.titles(b) == ["BRAVO", "CHARLIE"] and desk.state(b)["tab"] == bravo, "The release after it joins nothing")
    untouched()

    t.say("Drop it at the end of the other window's tab bar")
    t.window = b
    end = desk.on_screen(b, t.find(f"tab-slot-{charlie}").at(.95))
    desk.lift(a)
    desk.to(content[0] - 200, content[1] - 100)  # Escape left it right at `content`.
    desk.to(*content)
    t.soon(lambda: covered() > .15, "Over the content, it shows a split")
    t.shot("over-content")
    desk.to(*end)
    t.soon(lambda: covered() < .02, "Over the tab bar, no split shows")
    t.shot("over-tab-bar")
    t.release()
    t.window = b
    t.wait(lambda: len(desk.titles(b)) == 3, "The other window has a third tab", 15)
    t.wait(lambda: list(desk.windows()) == [b], "The emptied window closes")
    t.settle()
    t.check(desk.titles(b).index("BRAVO") < desk.titles(b).index("CHARLIE") and desk.titles(b).count("ALPHA") == 1, f"ALPHA is in it once ({', '.join(desk.titles(b))})")
    t.check(t.state()["tab"] == tab and sorted(t.tab_panes(tab)) == sorted(pids), "ALPHA is shown, with both its panes")
    every = {**pids, **others}
    t.check(all(t.pid(p) == pid for p, pid in every.items()), "Every shell is the same process")
    t.check("KEPT-42" in t.text(alpha, scrollback=True), "Its output came along")
    t.check(home not in {row["id"] for row in sessions(t).values()}, "The emptied session is gone")
    for pane, word in ((alpha, "MOVED"), (second, "ALSO")):
        types(b, pane, word)
    t.check("MOVED-42" not in t.text(second), "Each pane gets only its own text")

    t.click(t.find(f"pane-header-{alpha}").at(.2))  # The tab is named after its focused pane.
    t.wait(lambda: "ALPHA" in desk.titles(b), "The tab reads ALPHA", quiet=True)
    t.say("Drag ALPHA out again: with several tabs it gets a window of its own")
    t.window = b
    t.move(t.find(f"tab-{tab}").at(.3))
    t.press()
    self_at = desk.on_screen(b, t.at)
    desk.point = self_at
    desk.to(self_at[0] - 60, self_at[1] + 300, 1, follows=False)
    desk.to(*away, .8, follows=False)
    t.release()
    t.wait(lambda: len(desk.titles(b)) == 2 and len(desk.windows()) == 2, "It has left for a window of its own", 15)
    c = next(w for w in desk.windows() if w != b)
    t.wait(lambda: desk.state(c)["ready"] and desk.titles(c) == ["ALPHA"], "That window has ALPHA alone", 15)
    t.window = c
    t.settle()
    third = desk.state(c)["workspace"]
    t.check(third not in (home, its), f"It has a new session ({third})")
    x, y = desk.lift(c)
    desk.to(x + 80, y + 60)
    t.check(set(desk.windows()) == {b, c} and desk.grip_kept(c), "Dragging its only tab now moves that window")

    t.say("Go on into the other window's content, and drop it there")
    desk.to(*content, 1)
    t.soon(lambda: covered() > .15, "The preview shows")
    seen = set()
    t.release()
    def joined():
        now = desk.state(b)
        seen.add(now["tab"])
        return list(desk.windows()) == [b] and len(now["metadata"]) == len(every)
    t.wait(joined, "Both panes join, and the emptied window closes", 15)
    t.window = b
    t.settle()
    t.check(seen == {bravo} and t.state()["tab"] == bravo, "The window shows BRAVO all the time")
    t.check(set(t.tab_panes(bravo)) >= set(pids) and desk.titles(b)[1:] == ["CHARLIE"] and len(t.order()) == 2, "The panes are in BRAVO's tab, and no other tab is left")
    t.check(all(t.pid(p) == pid for p, pid in every.items()), "Every shell is the same process")
    for pane in pids:
        types(b, pane, f"JOINED{pane}")
    t.shot("joined")
    t.check([row["id"] for row in sessions(t).values()] == [its], "Only the second window's session is left")


def changed_in(t, window, rest, area):
    """The share of the content that differs from `rest`."""
    keep, t.window = t.window, window
    try:
        return t.changed(rest, area, by=6)
    finally:
        t.window = keep
