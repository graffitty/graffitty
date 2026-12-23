"""Expand a tile over Main View and bring it back, also while a focus change is
still on its way, and after visits to another session."""
from harness import address

SETUP = {"client": '[effects]\nprofile = "off"\n'}


def play(t):
    first = t.state()["pane"]
    pid, home = t.pid(first), t.state()["workspace"]
    second = t.split(first)
    tiles = {p: t.rect(p) for p in (first, second)}
    area = t.state()["area"]
    fills = lambda pane: abs(t.rect(pane)[2] - tiles[first][2] - tiles[second][2]) < 40 and abs(t.rect(pane)[3] - tiles[pane][3]) < 1
    painted = lambda: all(max(abs(a - b) for a, b in zip(t.box(p), t.rect(p))) < 1 for p in tiles)
    back = lambda: painted() and all(max(abs(a - b) for a, b in zip(t.rect(p), tiles[p])) < 1 for p in tiles)

    def press():
        """The first pane's Expand button, where it is painted now."""
        t.move(t.find(f"pane-header-{first}").at(.4))
        t.capture(draw=True)
        t.click(t.button(f"pane-header-{first}", "expand"))

    t.say("Expand the pane without the keyboard with its title button")
    t.check(t.state()["pane"] == second, "The new pane has the keyboard")
    press()
    t.wait(lambda: fills(first), "The pane fills Main View")
    t.settle()
    t.check(t.state()["pane"] == first, "It has the keyboard")
    t.check(t.box(first)[2] > area[2] * .9, "It is painted that wide")
    columns = t.state()["panes"][str(first)]["columns"]
    t.shot("expanded")
    t.run("echo big-$((40+2))", first, "big-42")

    t.say("Go to another session and back: it stays expanded")
    t.action("NewSession")
    t.wait(lambda: t.state()["workspace"] != home and t.state()["ready"], "Another session opens", 20)
    t.settle()
    other = t.state()["workspace"]
    t.action("LastSession")
    t.wait(lambda: t.state()["workspace"] == home and t.state()["ready"], "Last Session goes back", 20)
    t.settle()
    t.check(t.state()["pane"] == first and fills(first), "The same pane is expanded and has the keyboard")
    t.check(t.state()["panes"][str(first)]["columns"] == columns, "Its terminal kept its size")
    t.action("LastSession")
    t.wait(lambda: t.state()["workspace"] == other and t.state()["ready"], "Last Session goes to the other one again", 20)
    t.settle()
    t.action("LastSession")
    t.wait(lambda: t.state()["workspace"] == home and t.state()["ready"], "And back", 20)
    t.settle()

    t.say("Restore it")
    t.action("ExpandPaneToMainView")
    t.wait(back, "Both tiles have their places back")
    t.settle()

    t.say("Click the other pane and expand this one at once")
    for turn in range(3):
        t.click(t.find(f"terminal-surface-{second}").at(.5, .7))
        press()
        t.wait(lambda: fills(first), f"Turn {turn + 1}: it expands")
        t.settle()
        t.check(t.state()["pane"] == first, f"Turn {turn + 1}: it has the keyboard")
        press()
        t.wait(back, f"Turn {turn + 1}: the same button restores both tiles")
        t.settle()

    t.say("Expand and restore right after each other")
    t.click(t.find(f"terminal-surface-{second}").at(.5, .7))
    t.action("ExpandPaneToMainView")
    t.action("ExpandPaneToMainView")
    t.settle()
    t.wait(lambda: t.settle() and back(), "Both tiles are where they were")
    t.check(t.pid(first) == pid and set(t.tab_panes()) == {first, second}, "The panes and their shells are the same")
    t.check(all(address(p) in t.state()["rects"] for p in (first, second)), "Neither is hidden")
