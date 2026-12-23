"""Tabs carried between windows, a bar with more tabs than fit, and a second
window on a remote server. Ported from a Windows replay: Windows itself is not covered."""
from harness import free_port

from _windows import Desk
from _apps import App

SETUP = {"client": '[effects]\nprofile = "off"\n'}
REMOTE = f'[remote]\nenabled = true\nbind_address = "127.0.0.1"\nport = {free_port()}\n'
COUNT = 14


def zoomed(t, scale):
    """Zoom the tab in use and return its view."""
    x, y, w, h = t.state()["area"]
    t.move(x + w / 2, y + h / 2)
    t.pinch(scale)
    return t.settle()["view"]


def play(t):
    desk = Desk(t)
    near = lambda a, b: all(abs(a[k] - b[k]) < .5 for k in ("scale", "x", "y"))
    first = t.windows()[0]["id"]
    home, pane = t.state()["tab"], t.state()["pane"]
    pids = {pane: t.pid(pane)}
    t.type('"$GRAFFITTY_BIN" pane rename ORIGIN; clear', enter=True)
    t.wait(lambda: desk.titles(first) == ["ORIGIN"], "The first tab is named ORIGIN", quiet=True)
    desk.say("ORIGINAL", "32")
    view = zoomed(t, .75)

    def choose(name):
        """Pick a tab in the list of all tabs."""
        t.click("commands")
        rows = lambda: [e for e in t.elements() if e.name.startswith("tab-result-")]
        t.wait(rows, "The list of all tabs opens", quiet=True)
        t.type(name)
        t.wait(lambda: len(rows()) == 2, f"The list finds the tab {name} and its pane", quiet=True)
        desk.shot("tab-list")
        t.click("tab-result-0")
        t.wait(lambda: not rows(), "The list closes", quiet=True)
        return t.settle()

    t.say("Carry the tabs of two other windows into this one, one at a time")
    moved = []
    for index in range(2):
        other = desk.new()
        mine = t.state()
        moved.append((mine["tab"], mine["pane"]))
        pids[mine["pane"]] = t.pid(mine["pane"])
        desk.say(f"MOVED_{index}", "36")
        desk.join(other, first)
        t.check(t.state()["tab"] == mine["tab"] and t.pid(mine["pane"]) == pids[mine["pane"]], "The tab keeps its number and shell")
        t.check(f"MOVED_{index}_42" in t.text(mine["pane"]), "And its output")
        desk.use(first)
    t.check(list(desk.windows()) == [first] and set(t.order()) == {home, *(tab for tab, _ in moved)}, "One window has all three tabs")
    now = choose("ORIGIN")
    t.check((now["tab"], now["pane"]) == (home, pane), "The list goes back to the original tab and pane")
    t.check(near(now["view"], view), "At its own zoom and place")
    t.check(t.pid(pane) == pids[pane] and "ORIGINAL_42" in t.text(pane), "With its shell and text")

    t.say(f"Open {COUNT} tabs in a narrow window")
    # A resize alone never scrolls the bar; selecting a tab does.
    t.ask("resize", width=480, height=700)
    t.wait(lambda: t.state()["size"][0] == 480, "The window is narrow", quiet=True)
    t.settle()
    t.open_tabs(COUNT)
    t.settle()
    order = t.order()
    for tab in order:
        for each in t.tab_panes(tab):
            pids.setdefault(each, t.state()["metadata"][str(each)]["pid"])
    last = order[-1]

    def whole(tab):
        """Is all of the tab between the bar's ends?"""
        slot = t.elements(f"tab-slot-{tab}")
        return bool(slot) and slot[0].visible[2] > slot[0].bounds[2] - 1

    t.need(t.has("tab-scroll-‹") and t.has("tab-scroll-›"), "The bar has buttons for previous and next tabs")
    t.check(t.state()["tab"] == last and whole(last) and not whole(order[0]), "The last tab is selected and in sight, the first is not")
    desk.shot("bar-end")

    def step(button, tab):
        for _ in range(COUNT * 2):
            if whole(tab):
                return True
            before = [e.bounds for e in t.elements() if e.name.startswith("tab-slot-")]
            t.click(button)
            t.wait(lambda: [e.bounds for e in t.elements() if e.name.startswith("tab-slot-")] != before, "The bar scrolls", 5, quiet=True)
            t.settle()
        return False
    t.check(step("tab-scroll-‹", order[1]) and not whole(last), "Previous scrolls back to the early tabs")
    t.check(t.state()["tab"] == last, "Scrolling selects nothing")
    desk.shot("bar-start")
    t.click(f"tab-{order[1]}")
    t.wait(lambda: t.state()["tab"] == order[1], "The tab found there is selected with a click")
    t.settle()
    t.check(step("tab-scroll-›", last), "Next scrolls on to the last tab")
    t.click(f"tab-{last}")
    t.wait(lambda: t.state()["tab"] == last, "Which a click selects")
    t.settle()
    now = choose("ORIGIN")
    t.check((now["tab"], now["pane"]) == (home, pane) and whole(home), "The list selects the original tab, and the bar shows it")
    desk.shot("bar-origin")
    now = t.state()
    t.check(now["layout"]["order"] == order, "The tabs keep their order")
    t.check({p: now["metadata"][str(p)]["pid"] for p in pids} == pids, "Every shell is the same process")

    t.say("Sign a second window in to another server, and open a window there")
    with App(t, "far", server_config=REMOTE, client=SETUP["client"]) as far:
        remote, there = far.remote(), far.state()["pane"]
        remote_tab, remote_pid = far.state()["tab"], far.pid(there)
        second = desk.new()
        zoomed(t, .7)
        parked = t.state()
        parked_pid = t.pid(parked["pane"])
        desk.connect(remote["url"], remote["token"])
        t.run("echo REMOTE_$((40+2))", there, "REMOTE_42")
        child = desk.new()
        its = t.state()
        child_pid = t.pid(its["pane"])
        t.check(its["pane"] != there and child_pid not in (remote_pid, parked_pid, *pids.values()), "The new window has a shell of its own")
        zoom = zoomed(t, .8)
        t.say("Move the remote window's only tab into the new one")
        desk.join(second, child, closes=False)
        t.check(t.state()["tab"] == remote_tab and t.pid(there) == remote_pid and "REMOTE_42" in t.text(there), "The tab keeps its number, shell and output")
        t.select_tab(t.order().index(its["tab"]))
        now = t.settle()
        t.check(now["pane"] == its["pane"] and t.pid(its["pane"]) == child_pid and near(now["view"], zoom), "The window's own tab keeps its shell and view")
        desk.shot("remote-child")
        t.window = first
        t.check(t.state()["pane"] == pane and t.pid(pane) == pids[pane], "The first window is untouched")
        # GPUI's documented way: the window whose last remote session has gone shows
        # its local one again.
        t.say("The emptied window goes back to this computer")
        t.window = second
        t.soon(lambda: second in desk.windows() and t.state()["ready"] and t.state()["workspace"] == parked["workspace"], "It shows its local session again", 20)
        now = desk.use(second)
        t.check(now["pane"] == parked["pane"] and t.pid(parked["pane"]) == parked_pid, "With the same tab and shell")
        t.check(near(now["view"], parked["view"]), f"At the same zoom and place ({now['view']}, {parked['view']})")
        t.run("echo RETURNED_$((40+2))", expect="RETURNED_42")
        desk.shot("returned")
        t.window = first
        t.check(t.pid(pane) == pids[pane], "The first window's shell goes on")
        far.check(far.pid(there) == remote_pid, "The remote shell goes on")
