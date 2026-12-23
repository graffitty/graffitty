"""Separate windows: own terminals and views, tabs moved between them, layout
undo in each, and a remote server in one that can come back. Ported from
Windows replays: Windows itself is not covered."""
from harness import free_port

from _windows import Desk
from _apps import App

SETUP = {"client": '[effects]\nprofile = "off"\n'}
REMOTE = f'[remote]\nenabled = true\nbind_address = "127.0.0.1"\nport = {free_port()}\n'


def colored(t, channel):
    """The pixels of the content plainly in one colour: 0 red, 1 green, 2 blue."""
    data = t.pixels(t.capture(draw=True), t.state()["area"]).getdata()
    return sum(p[channel] > max(v for i, v in enumerate(p) if i != channel) + 70 for p in data)


def play(t):
    desk = Desk(t)
    first = t.windows()[0]["id"]
    one, home = t.state()["pane"], t.state()["workspace"]
    t.say("Open a second window; print red in one and blue in the other")
    second = desk.new()
    two = t.state()["pane"]
    pids = {two: t.pid(two)}
    t.check(t.state()["workspace"] != home, "It has a session of its own")
    desk.say("SECOND_WINDOW_BLUE", "38;2;60;90;255")
    desk.use(first)
    pids[one] = t.pid(one)
    t.check(pids[one] != pids[two], "Its shell is another process")
    desk.say("FIRST_WINDOW_RED", "38;2;255;60;60")
    for window, name, own, other in ((first, "red", 0, 2), (second, "blue", 2, 0)):
        desk.use(window)
        t.check(colored(t, own) > 200 and colored(t, other) == 0, f"The {name} window shows its own colour alone")
        desk.shot(f"window-{name}")
    t.check("FIRST" not in desk.text(second, two) and "SECOND" not in desk.text(first, one), "Neither has the other's text")

    t.say("Zoom, pan and fit in the first window")
    desk.use(first)
    before, mine = desk.view(second), desk.view(first)
    x, y, w, h = t.state()["area"]
    t.move(x + w / 2, y + h / 2)
    t.pinch(.7)
    t.settle()
    t.pan(20, 10)
    t.settle()
    t.check(desk.view(first)[2] != mine[2], "Its own view changes")
    t.action("FitToPane")
    t.settle()
    t.check(desk.view(second) == before, "The second window's view, panes and font stay the same")
    t.action("FitToMainView")
    t.settle()

    t.say("Undo a divider drag in each window")
    def divide(window, amount):
        desk.use(window)
        left = t.state()["pane"]
        other = t.split(left)
        pids[other] = t.pid(other)
        t.settle()
        old = desk.state(window)["rects"]
        x, y, w, h = t.rect(left)
        t.drag((x + w + 4, y + h / 2), (x + w + 4 + amount, y + h / 2))
        t.settle()
        new = desk.state(window)["rects"]
        t.check(abs(new[f"t{left}"][2] - w - amount) < 12, f"The divider moves by {amount}")
        return old, new
    sizes = lambda window: desk.state(window)["rects"]
    old_a, new_a = divide(first, 130)
    old_b, new_b = divide(second, -110)
    desk.use(first)
    t.keys("cmd+z")
    t.soon(lambda: sizes(first) == old_a, "Undo restores the first window's panes exactly", 5)
    t.check(sizes(second) == new_b, "The second window's stay divided")
    desk.use(second)
    t.keys("cmd+z")
    t.soon(lambda: sizes(second) == old_b, "Undo there restores its own", 5)
    desk.use(first)
    t.keys("cmd+shift+z")
    t.soon(lambda: sizes(first) == new_a, "Redo brings the first window's back", 5)
    t.check(sizes(second) == old_b, "The second window's stay undone")
    t.settle()
    for window, name in ((first, "redo"), (second, "undo")):
        desk.use(window)
        desk.shot(f"window-{name}")

    t.say("Move a tab of the first window into the second, then to a window of its own")
    desk.use(first)
    home_tab = t.state()["tab"]
    t.keys("cmd+t")
    t.wait(lambda: t.state()["tab"] != home_tab and t.state()["ready"], "A tab opens", quiet=True)
    t.settle()
    carried, three = t.state()["tab"], t.state()["pane"]
    pids[three] = t.pid(three)
    desk.say("CARRIED_OUTPUT", "35")
    middle = desk.tear(first, carried)
    desk.join(middle, second)
    t.check(t.state()["tab"] == carried and t.pid(three) == pids[three] and "CARRIED_OUTPUT_42" in t.text(three),
            "The tab keeps its number, shell and output")
    detached = desk.tear(second, carried)
    t.check(detached not in (first, second) and t.order() == [carried] and t.pid(three) == pids[three], "It leaves alone, with its shell")
    desk.shot("detached")

    t.say("Bring every tab into the first window")
    desk.join(detached, first)
    desk.join(second, first)
    t.check(list(desk.windows()) == [first], "Only the first window is left")
    t.check(len(t.order()) == 3 == len(set(t.order())), "It has each tab once")
    now = t.state()["metadata"]
    t.check({p: now[str(p)]["pid"] for p in pids} == pids, "Every shell is the same process")
    t.select_tab(t.order().index(home_tab))
    t.click(t.find(f"pane-header-{one}").at(.2))
    desk.say("CONSOLIDATED", "31", one)
    desk.shot("consolidated")

    t.say("Sign a second window in to another server")
    with App(t, "far", server_config=REMOTE, client=SETUP["client"]) as far:
        remote, there = far.remote(), far.state()["pane"]
        window = desk.new()
        mine = t.state()
        pane, pid = mine["pane"], t.pid(mine["pane"])
        desk.say("PARKED_LOCAL", "34")
        x, y, w, h = mine["area"]
        t.move(x + w / 2, y + h / 2)
        t.pinch(.7)
        t.settle()
        mine = t.state()
        desk.connect(remote["url"], remote["token"])
        t.check(t.window == window and t.state()["pane"] == there and t.pid(there) == far.pid(there), "The same window shows the other server's terminal")
        t.run("echo REMOTE_$((40+2))", there, "REMOTE_42")
        far.soon(lambda: "REMOTE_42" in far.text(there), "What is typed there reaches that server")
        desk.shot("remote")
        t.check(desk.state(window)["workspace"] == far.state()["workspace"], "It is in the server's session")
        desk.use(first)
        t.run("echo LOCAL_$((40+2))", one, "LOCAL_42")
        t.check("LOCAL_42" not in far.text(there) and "REMOTE_42" not in t.text(one), "And neither terminal gets the other's")
        t.say("Return to this computer")
        desk.use(window)
        t.menu("Return to This Computer")
        t.wait(lambda: t.state()["ready"] and t.state()["workspace"] == mine["workspace"], "The window shows its local session again", 20)
        now = desk.use(window)
        t.check(now["pane"] == pane and t.pid(pane) == pid and "PARKED_LOCAL_42" in t.text(pane), "The same tab, shell and text")
        t.check(all(abs(now["view"][k] - mine["view"][k]) < .5 for k in ("scale", "x", "y")), f"At the same zoom and place ({now['view']}, {mine['view']})")
        t.run("echo RETURNED_$((40+2))", pane, "RETURNED_42")
        desk.shot("returned")
        far.run("echo STILL_$((40+2))", there, "STILL_42")
        t.window = first
        t.check(t.pid(one) == pids[one], "The first window's shell is untouched")
