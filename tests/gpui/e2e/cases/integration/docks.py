"""The docked panels: hide and show them, move one to another edge, take it out
into a window of its own and put it back."""
SETUP = {"client": '[effects]\nprofile = "off"\n'}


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
