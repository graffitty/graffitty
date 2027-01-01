"""The docked panels: hide and show them, move one to another edge, take it out
into a window of its own and put it back. One drag takes the Sessions panel out
and back; letting go over its list folds nothing, nor does dragging a computer's name out."""
COMPUTER = "server-shared://local"
SETUP = {"client": '[effects]\nprofile = "off"\n'}


def sessions_out_and_back(t):
    """Without letting go in between. The release lands on the computer's name in the list."""
    panel = lambda: next(name for name, p in t.state()["hits"]["panels"].items() if p["name"] == "sessions")
    rows = lambda: [name for name, _ in t.state()["hits"]["panels"][panel()]["hits"] if name.startswith("session-")]
    x, y, w, h = t.state()["area"]
    t.drag((x - 4, y + h * .8), (x + 230, y + h * .8))
    t.wait(lambda: t.has("dock-title-1"), "Wide enough, the panels show their names")
    t.settle()
    listed = rows()
    t.check(listed, "Sessions lists this computer's session")
    t.move(t.button(panel(), COMPUTER))
    name = t.at
    x, y, w, h = t.state()["area"]
    t.window = t.windows()[0]["id"]  # The pointer's places count from here, also over the panel's own window.
    t.move(t.find("dock-title-1").at(.3))
    t.press()
    t.move((x + w * .5, y + h * .5), seconds=.6)
    t.wait(lambda: len(t.windows()) == 2, "The panel comes along in a window of its own")
    t.move(name, seconds=.6)
    t.settle()
    t.shot("sessions-over-its-place")
    t.release()
    t.wait(lambda: len(t.windows()) == 1 and t.has("dock-title-1"), "It docks again")
    t.settle()
    t.check(rows() == listed, "The session is still listed")
    x, y, w, h = t.state()["area"]
    for place, where in (((x + w * .5, y + h * .5), "over the terminal"), (None, "back on the name")):
        t.move(t.button(panel(), COMPUTER))
        name = t.at
        t.press()
        t.move((x + w * .5, y + h * .5), seconds=.4)
        if place is None:
            t.move(name, seconds=.4)
        t.release()
        t.settle()
        t.check(rows() == listed, f"The computer's name dragged out and let go {where} folds nothing")
    t.click(t.button(panel(), COMPUTER))
    t.wait(lambda: not rows(), "A click on the computer's name folds it")
    t.click(t.button(panel(), COMPUTER))
    t.wait(lambda: rows() == listed, "Another click unfolds it")


def play(t):
    pane = t.state()["pane"]
    pid = t.pid(pane)
    main = t.windows()[0]["id"]
    size = t.state()["size"]
    area = lambda: t.state()["area"]
    # The room that panels take at the left, top and bottom.
    room = lambda: (area()[0], area()[1] - t.bar(), size[1] - area()[1] - area()[3])

    def carry(target):
        """Drag the panel's title, rest at `target`, then let go."""
        t.window = main  # The pointer's places count from here, also over the panel's own window.
        t.move(t.find("dock-title-3").at(.3))
        t.press()
        t.move(target, seconds=.8)
        t.wait(lambda: len(t.windows()) == 2, "The panel comes along in a window of its own")
        t.settle()
        t.shot(f"carried-{int(target[1])}")
        t.release()

    t.say("Take Sessions out and back in one drag")
    sessions_out_and_back(t)

    t.say("Open Resource Monitor")
    before = room()
    t.action("ResourceMonitor")
    t.wait(lambda: t.has("dock-title-3"), "It opens along the bottom")
    t.settle()
    opened = room()
    t.check(opened[2] > before[2] + 100 and opened[:2] == before[:2], "The workspace gives it that room")
    t.check(t.rect(pane)[3] < area()[3] + 1, "The terminal fits above it")

    t.say("Hide every panel, then show them")
    t.action("ToggleSidePanels")
    t.settle()
    t.check(max(room()) < 9 and not t.has("dock-title-3"), "The workspace has the whole window")
    t.action("ToggleSidePanels")
    t.wait(lambda: t.settle() and room() == opened, "They come back where they were")

    t.say("Drag it to the top edge")
    carry((area()[0] + area()[2] / 2, t.bar() + 8))
    t.wait(lambda: t.settle() and room()[1] > 100, "It docks at the top")
    t.check(room()[2] == before[2], "The bottom is free again")
    t.shot("top")
    t.action("ToggleSidePanels")
    t.settle()
    t.action("ToggleSidePanels")
    t.wait(lambda: t.settle() and room()[1] > 100, "Hidden and shown, it is still at the top")

    t.say("Drag it out")
    x, y, w, h = area()
    carry((x + w * .45, y + h * .6))
    t.settle()
    t.check(len(t.windows()) == 2, "It stays a window of its own")
    t.check(room() == before, "The workspace has its room back")
    t.shot("floating")

    t.say("Close it and open it again")
    t.action("ResourceMonitor")
    t.wait(lambda: len(t.windows()) == 1, "Its command closes it")
    t.action("ResourceMonitor")
    t.wait(lambda: len(t.windows()) == 2, "It opens as a window again")

    t.run("echo docks-$((40+2))", pane, "docks-42")
    t.check(t.pid(pane) == pid and any(w["id"] == main for w in t.windows()), "The terminal works on")
