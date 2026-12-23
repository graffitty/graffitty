from _camera import Flight

SETUP = {"client": '[effects]\nprofile = "off"\n'}


def play(t):
    first = t.state()["pane"]
    second = t.split(first)
    third = t.split(second)
    header = lambda pane: t.find(f"pane-header-{pane}").at(.3)
    for world in ("flat-3d", "flat-2d"):
        t.set_world(world)
        t.settle()
        if world == "flat-3d":
            t.say("Close the first pane while the third is selected")
            t.click(header(third))
            t.type_into(first, "exit")
            t.wait(lambda: t.tab_panes() == [second, third], "The first pane closes")
            t.click(header(third))
            t.settle()
        for pane, name in ((second, "second"), (third, "third")):
            t.say(f"{world}: select the {name} pane")
            flight = Flight(t, lambda: t.click(header(pane)))
            t.check(flight.end["pane"] == pane, f"The {name} pane is selected")
            t.check(not flight.animated, "No tab transition plays")
            t.check(all(s["view"] == flight.start["view"] for _, s in flight.frames), "The view stays still")
        t.shot(world)
