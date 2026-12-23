import math

from _stash import Stash

SETUP = {"client": '[effects]\nprofile = "off"\n'}  # Typing would move the camera.


def play(t):
    s = Stash(t)
    t.labelled_tabs("ALPHA")
    alpha = t.state()["pane"]
    beta = t.split(alpha)
    pids = {p: t.pid(p) for p in (alpha, beta)}
    s.paint(beta)
    s.settle()
    icons = lambda: {name for name, _ in t.state()["hits"]["headers"].get(f"pane-header-{beta}", [])}
    grid = t.state()["panes"][str(beta)]
    grid = grid["columns"], grid["rows"]
    now_grid = lambda: tuple(t.state()["panes"][str(beta)][k] for k in ("columns", "rows"))

    t.say("Overview: titles stay readable, and small icons go away")
    s.overview()
    t.move(t.find(f"pane-header-{beta}"))
    s.settle()
    t.check(not icons() & {"filetree", "chromium", "split_right", "split_down"}, f"No action icon can be clicked ({sorted(icons())})")
    t.check(now_grid() == grid, "The terminal grid does not reflow")
    title = t.find(f"pane-header-{beta}").bounds
    t.check(title[3] > 8, f"The title row is still there ({title[3]:.0f} pt high)")
    t.shot("overview")

    t.say("Drag BETA by its title to the right of the main area")
    ax, ay, aw, ah = t.state()["area"]
    s.drop(beta, ax + aw + 120, ay + 100)
    t.need(s.stashed(beta), "BETA is stashed outside the main area")
    stash, saved = t.rect(beta), t.tab_layout()
    s.rendered(beta)

    t.say("Pinch over the stash to look closely")
    at = t.find(f"pane-{beta}").at()
    t.move(at)
    view = t.state()["view"]
    anchor = (at[0] - view["x"]) / view["scale"], (at[1] - ay - view["y"]) / view["scale"]
    t.pinch(4.5)
    s.settle()
    view = t.state()["view"]
    there = view["x"] + anchor[0] * view["scale"], ay + view["y"] + anchor[1] * view["scale"]
    t.check(view["scale"] > 1, f"The view stays at the stash, at {view['scale']:.2f}x")
    t.check(math.dist(there, at) < 8, f"The point under the pointer stays there ({math.dist(there, at):.1f} pt off)")

    def centre():
        x, y, w, h = t.state()["area"]
        middle = x + w / 2, y + h / 2
        box = t.on_sheet(stash[0] + stash[2] / 2, stash[1] + stash[3] / 2)
        t.pan(middle[0] - box[0], middle[1] - box[1], start=middle)
        s.settle()
        box = t.on_sheet(stash[0] + stash[2] / 2, stash[1] + stash[3] / 2)
        t.check(math.dist(box, middle) < 12, "A right-button drag centres the stash")

    t.say("Drag with the right button to centre it")
    centre()
    t.check(t.find(f"pane-{beta}").bounds[2] > stash[2] * .9, "It is at a readable size")
    y = t.state()["area"][1]
    header = t.on_sheet(stash[0], stash[1] + 15)[1]
    if header < y + 20:  # The pane is taller than the window: bring its title into view.
        t.pan(0, y + 40 - header)
        s.settle()
    t.move(t.find(f"pane-header-{beta}").at(.5))
    t.soon(lambda: {"split_right", "split_down", "close"} <= icons(), "The action icons are back")
    t.shot("close-up")
    t.say("Type there: the view stays")
    t.click(t.find(f"terminal-surface-{beta}").at(.5, .6))
    t.wait(lambda: t.state()["pane"] == beta, "A click gives it the keyboard")
    before = s.settle()["view"]
    t.run("echo closeup-$((1+1))", beta, "closeup-2")
    t.check(s.settle()["view"] == before, "Typing does not move the view")
    t.scroll(-60, dx=-60)
    t.check(s.settle()["view"] == before, "Two-finger scrolling does not move the workspace")
    t.pinch(.7)
    t.pinch(1 / .7)
    s.settle()
    t.check(t.tab_layout() == {**saved, "focused": t.tab_layout()["focused"]}, "None of this moves a pane or changes the tiles")
    s.paint(beta)

    t.say("Main View is the way home, and a right-button drag goes straight back")
    def home():
        t.action("FitToMainView")
        s.settle()
        now = t.state()
        t.check(now["framing"] == "Main" and abs(now["zoom"] - 1) < .001, "Fit to Main View resets the view")
        t.check(math.dist(t.on_sheet(ax, ay), (ax, ay)) < 1, "The main area fills the window")
    home()
    s.same_place(beta, stash, "BETA stays stashed")
    centre()
    s.rendered(beta)

    t.say("Look at the same stash in Bistro")
    t.open_bistro()
    home()
    centre()
    s.rendered(beta)
    s.same_place(beta, stash, "The other world keeps its place")
    t.shot("bistro-close-up")
    t.say("Double-click its small title in Overview")
    s.overview()
    x, y, w, h = t.state()["area"]
    if not t.elements(f"pane-header-{beta}") or t.find(f"pane-header-{beta}").at(.2)[0] > x + w - 5:
        t.pan(-w * .3, 0)
        s.settle()
    t.double_click(t.find(f"pane-header-{beta}").at(.2))
    s.settle()
    t.move(t.find(f"pane-header-{beta}").at(.5))
    s.settle()
    t.check(t.state()["view"]["scale"] >= .8, f"It opens at a readable size ({t.state()['view']['scale']:.2f}x)")
    t.check({"split_right", "split_down", "close"} <= icons(), "All its icons are there")
    s.same_place(beta, stash, "It is not moved or unstashed")
    s.rendered(beta)
    home()
    s.same_place(beta, stash, "Going home leaves it stashed")
    t.check(all(t.pid(p) == pid for p, pid in pids.items()), "Both panes keep their shells")
    t.check(len(t.order()) == 1, "No tab was created")
