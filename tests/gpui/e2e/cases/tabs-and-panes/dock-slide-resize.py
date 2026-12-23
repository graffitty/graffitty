"""Resize the window while Cmd+B hides or shows the side panels.

The key lays the terminals out for the panels' final place at once, before they
slide. A resize lays them out once more. Never for panels halfway, nor for the
old panels in the new window.

GPUI only: it has no shared scenario."""
import time

SETUP = {"client": '[terminal]\ncursor_blink = "off"\n[effects]\nprofile = "off"\n'}
SIZES = (1501, 683), (1387, 611)  # Odd: a 2x screen then lays out half points.


def play(t):
    t.ask("resize", width=SIZES[0][0], height=SIZES[0][1])
    t.wait(lambda: t.state()["size"] == list(SIZES[0]), "The window starts at an odd size", quiet=True)
    t.settle()
    pane, shell = t.state()["pane"], t.pid(t.state()["pane"])

    def server():
        """The area this tab is laid out for on the server."""
        return tuple(t.state()["layout"]["tabs"][str(t.state()["tab"])]["area"])

    def toggle(zoomed, during, size):
        """Cmd+B, and a resize right with it or once the panels move."""
        before, seen, old = server(), [], t.state()["size"]
        panels = t.has("dock-sidebar-edge-0")
        t.keys("cmd+b")
        if during:
            t.wait(lambda: "drag" in t.state()["moving"] or t.has("dock-sidebar-edge-0") != panels, "The panels slide", 3, quiet=True)
        t.ask("resize", width=size[0], height=size[1])
        since = last = time.monotonic()
        while time.monotonic() - since < 1.5 and time.monotonic() - last < 8:  # A late correction would come in this time.
            now = server()
            if now != (seen or [before])[-1]:
                seen.append(now)
                since = time.monotonic()
            time.sleep(.004)
        t.settle()
        area = tuple(t.state()["area"])
        when = "as they slide" if during else "with the key"
        if zoomed:
            t.check(not seen, f"Zoomed out, resized {when}: the terminals keep their layout ({seen})")
        else:
            # What the final panels leave of the old window.
            first = (*area[:2], area[2] + old[0] - size[0], area[3] + old[1] - size[1])
            t.check(seen in ([area], [first, area]), f"In Main View, resized {when}: laid out for the key, then for the window ({seen})")
            t.check(all(abs(a - b) < 1 for a, b in zip(server(), area)) and all(n == int(n) for n in server()), f"It is this window's area, in whole points ({server()}, {area})")

    turn = 0
    for zoomed in (False, True):
        if zoomed:
            t.action("Overview")
            t.settle()
            t.need(t.state()["view"]["scale"] < .99, "The view is zoomed out")
        t.say("Zoomed out" if zoomed else "In Main View")
        for during in (False, True, False, True):
            turn += 1
            toggle(zoomed, during, SIZES[turn % 2])
    t.check(t.pid(pane) == shell, "The shell is the same")
    t.run("echo OK-$((40+2))", pane, "OK-42")
