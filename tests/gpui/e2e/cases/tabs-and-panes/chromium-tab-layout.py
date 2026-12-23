"""A Chromium pane with many pages, in a tab of its own.
GPUI has Push/Pull and None as tab transitions (world-settings.md), no Scatter."""
import math
import sys
from pathlib import Path

for suite in ("chromium", "flat-world"):
    sys.path.append(str(Path(__file__).parents[1] / suite))
from _camera import STILL, Film
from _page import Browser

from harness import address

SETUP = {"client": STILL}


def play(t):
    t.open_tabs(2)
    first, second = t.order()
    owner = t.tab_panes(second)[0]
    t.gft("pane", "list")  # From now on `gft` acts as this tab's shell, which may place its panes.
    t.say("Open a blank browser from the second tab's terminal")
    t.move(t.find(f"pane-header-{owner}").at(.3))  # Its buttons appear under the pointer.
    t.wait(lambda: t.has(f"pane-header-{owner}-chromium"), "The title bar shows its buttons", quiet=True)
    t.click(f"pane-header-{owner}-chromium")
    t.wait(lambda: len(t.tab_panes(second)) == 2, "The title bar's button opens a Chromium pane", 20)
    pane = next(p for p in t.tab_panes(second) if p != owner)
    browser = Browser(t, pane)
    browser.ready()
    t.check(len(browser.pages()) == 1 and browser.page()["url"] == "about:blank", f"It shows one blank page ({browser.page()['url']})")
    process = browser.host()["pid"]

    for world in ("flat-3d", "flat-2d"):
        t.say(f"{world}: leave the browser's tab and come back")
        for index in (0, 1):
            t.select_tab(index)
            t.set_world(world)
        if t.state()["pane"] != pane:
            t.click(t.find(f"pane-header-{pane}").at(.3))
        t.click(t.find(f"url-{pane}"))
        t.wait(lambda: t.state()["pane"] == pane, "The address bar has the keyboard", quiet=True)
        for tab, label in ((first, "Leaving"), (second, "Coming back")):
            f = Film(t, tab, [i * .06 for i in range(1, 6)])
            area = f.start["area"]
            moving = [p for p, fly in zip(f.pictures, f.flying) if fly]
            t.check(len(moving) > 1, f"{label} is animated ({len(moving)} pictures under way)")
            between = [min(t.changed(f.before, area, p), t.changed(f.landed, area, p)) for p in moving]
            t.check(max(between, default=0) > .02, f"{label} shows pictures unlike both tabs ({max(between, default=0):.0%} of the view)")
            f.pictures[2].save(t.folder / f"{world}-{label.lower().replace(' ', '-')}.png")
            t.shots.append(f"{world}-{label.lower().replace(' ', '-')}.png")
        t.check(t.state()["tab"] == second and t.state()["pane"] == pane, "The browser has the keyboard again")

    t.say("Add pages with + until ten overflow the pane")
    def plus_shown(label):
        plus, strip = t.find(f"page-new-{pane}"), t.find(f"page-strip-{pane}").bounds
        x, y, w, h = plus.bounds
        whole = all(abs(a - b) < .5 for a, b in zip(plus.bounds, plus.visible))
        inside = x >= strip[0] and x + w <= strip[0] + strip[2] and y >= strip[1] and y + h <= strip[1] + strip[3] + .5
        row = t.find(f"page-tabs-{pane}").bounds
        t.check(whole and inside, f"{label}: + is whole and inside the pane")
        t.check(x >= row[0] + row[2] - 1, f"{label}: + is to the right of the row that clips the tabs")

    for count in range(2, 11):
        t.click(f"page-new-{pane}")
        t.wait(lambda: len(browser.pages()) == count, f"Chromium has {count} pages", 20)
        t.settle()
        plus_shown(f"{count} pages")
    t.need(t.has(f"page-scroll-{pane}-0"), "Ten pages overflow the row")
    left = lambda: t.find(f"page-tabs-{pane}").bounds[0]
    pages = [p["id"] for p in browser.pages()]
    slot = lambda page: next(e.bounds for e in t.elements(f"page-{pane}-{page}"))
    row = t.find(f"page-tabs-{pane}").bounds
    ends = {"start": lambda: abs(slot(pages[0])[0] - row[0]) < 1,
            "end": lambda: abs(slot(pages[-1])[0] + slot(pages[-1])[2] - row[0] - row[2]) < 6}
    for name, delta in (("start", 5000), ("end", -5000), ("start", 5000)):
        t.move(row[0] + row[2] / 2, row[1] + row[3] / 2)
        t.scroll(0, dx=delta)
        t.wait(ends[name], f"The tabs scroll to their {name}")
        t.settle()
        plus_shown(f"Scrolled to the {name}")
        t.shot(f"scrolled-to-{name}")

    t.say("Close a page and add another")
    t.move(row[0] + row[2] / 2, row[1] + row[3] / 2)
    t.scroll(0, dx=-5000)  # The selected page, the last one, shows its close button.
    t.wait(ends["end"], "The tabs scroll to their end", quiet=True)
    t.settle()
    t.click(f"page-close-{pane}-{browser.page()['id']}")
    t.wait(lambda: len(browser.pages()) == 9, "Chromium has nine pages")
    t.move(t.find(f"url-{pane}"))
    t.settle()
    plus_shown("After closing one")
    t.click(f"page-new-{pane}")
    t.wait(lambda: len(browser.pages()) == 10, "+ still works from there: Chromium has ten pages", 20)
    t.settle()
    plus_shown("After adding one")
    pages = [p["id"] for p in browser.pages()]

    left, top = t.state()["area"][:2]
    spots = {owner: [left + 160, top + 100, 360, 260], pane: [left + 600, top + 100, 360, 260]}
    for held, pushed, label in ((owner, pane, "terminal"), (pane, owner, "browser")):
        t.say(f"Floating Pane Physics: drop the {label} against the other pane")
        # In the address bar the menu's shortcut moves the cursor.
        t.click(t.find(f"pane-header-{owner}").at(.1))
        t.wait(lambda: t.state()["pane"] == owner, "The terminal has the keyboard", quiet=True)
        t.set_physics(False)
        t.set_tiling(False)
        for p in (owner, pane):
            t.place(p, *spots[p])
        t.settle()
        t.set_physics(True)
        t.settle()
        before = {p: t.rect(p) for p in (held, pushed)}
        t.check(all(math.dist(before[p], spots[p]) < 1 for p in before), "Panes that do not touch stay where they are")
        corner, bar = t.find(f"pane-header-{pane}").bounds, t.find(f"url-{pane}").bounds
        offset, slips = (bar[0] - corner[0], bar[1] - corner[1]), []

        def look():
            painted = {e.name: e.bounds for e in t.elements()}  # One frame.
            corner, bar = painted[f"pane-header-{pane}"], painted[f"url-{pane}"]
            slips.append(math.dist((bar[0] - corner[0], bar[1] - corner[1]), offset))

        reach = 200 if held == owner else -200  # Over a third of the other pane's width.
        x, y = t.find(f"pane-header-{held}").at(.3)
        t.move(x, y)
        t.press()
        for i in range(1, 21):
            t.move(x + reach * i / 20, y, seconds=.03)
            look()
        t.release()
        while t.state()["moving"] or len(slips) < 60:
            look()
        t.settle()
        a, b = t.rect(owner), t.rect(pane)
        t.check(a[0] + a[2] <= b[0] + .5, "The panes end up side by side")
        t.check(t.tab_layout()["physics_anchor"] == address(held), f"The {label} is the held pane")
        t.check(math.dist(t.rect(held)[:2], (before[held][0] + reach, before[held][1])) < 2, f"The {label} stays where it was dropped")
        moved = math.dist(t.rect(pushed)[:2], before[pushed][:2])
        t.check(moved > 15, f"The other pane yields ({moved:.0f} points)")
        t.check(all(max(abs(a - b) for a, b in zip(t.rect(p)[2:], before[p][2:])) < .5 for p in before), "Both keep their size")
        t.check(max(slips) < 1, f"The browser's title bar and page move together ({max(slips):.1f} points apart at most)")
        t.shot(f"held-{label}")
    t.check(browser.host()["pid"] == process and [p["id"] for p in browser.pages()] == pages, "The same Chromium still has its ten pages")
