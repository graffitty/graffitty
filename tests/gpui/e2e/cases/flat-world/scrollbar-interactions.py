import time

SETUP = {"client": '[effects]\nprofile = "off"\n'}


def scrollbar(t):
    """Drag, click and hold the scroll bar with the mouse."""
    pane = t.state()["pane"]
    look = lambda: t.state()["panes"][str(pane)]
    # The menu pill floats over the workspace on Windows and Linux only.
    t.run("seq 1 2000", pane, "2000")
    t.settle()
    t.need(look()["history"] >= look()["rows"] * 4, "The output fills several pages of history")
    view = t.state()["view"]
    x, y, w, h = t.find("terminal-scroll-bar").bounds
    centre, above, below = ((x + w / 2, y + h * part) for part in (.5, .12, .88))

    def middle():
        """Setup: half-way through the history, with the thumb in the middle."""
        want = look()["history"] / 2
        t.move(t.find(f"terminal-surface-{pane}").at())
        for _ in range(4):
            if abs(look()["scroll"] - want) < 3:
                break
            t.scroll((want - look()["scroll"]) * 21, steps=20)
            t.settle()
        t.need(abs(look()["scroll"] - want) < 60, "The view is half-way up")
        return look()["scroll"]

    t.say("Drag the thumb up and down")
    for direction, part in (("older", -.2), ("newer", .2)):
        before = middle()
        t.move(centre)
        t.press()
        t.move((centre[0], centre[1] + h * part), seconds=.4)
        now = look()["scroll"]
        t.check((now - before) * -part > 2, f"Dragging the thumb shows {direction} rows ({before:.0f} to {now:.0f} rows up)")
        t.release()
        t.settle()
        t.check(abs(look()["scroll"] - now) < 2, "They stay when the button is released")
    t.say("Click the empty track above and below the thumb")
    for name, target, sign in (("above", above, 1), ("below", below, -1)):
        before = middle()
        t.click(target)
        t.soon(lambda: (look()["scroll"] - before) * sign > 0, f"Clicking {name} the thumb scrolls that way")
        t.settle()
    t.say("Hold the empty track, then release outside it")
    for name, target, sign in (("above", above, 1), ("below", below, -1)):
        before = middle()
        t.move(target)
        t.press()
        t.soon(lambda: (look()["scroll"] - before) * sign > 0, f"Pressing {name} the thumb scrolls at once")
        first = look()["scroll"]
        t.soon(lambda: (look()["scroll"] - first) * sign > look()["rows"], f"Holding {name} the thumb keeps scrolling")
        t.move((target[0] - 80, target[1]))
        t.release()
        stopped = look()["scroll"]
        time.sleep(.35)  # Longer than the track's repeat interval.
        t.check(abs(look()["scroll"] - stopped) < .01, "Releasing outside the track stops it")
    t.check(t.settle()["view"] == view, "The scroll bar never pans or zooms the view")
    before = t.ask("clipboard", text="NOTHING")["text"]
    t.action("Copy")
    t.check(t.ask("clipboard")["text"] == "NOTHING", "No press reaches the terminal: nothing is selected")


def wheel(t):
    """The wheel and the trackpad over the bar scroll the terminal, as beside it."""
    look = lambda: t.state()["panes"][str(t.state()["pane"])]
    t.say("Scroll with the pointer on the scroll bar")
    t.action("ScrollBottom")
    t.settle()
    for name, lines in (("The trackpad", False), ("The wheel", True)):
        for direction, sign in (("older", 1), ("newer", -1)):
            before = look()["scroll"]
            t.move(t.find("terminal-scroll-bar").at())
            for _ in range(3):
                t.scroll(sign * (3 if lines else 120), lines=lines)
            t.soon(lambda: (look()["scroll"] - before) * sign > 2, f"{name} shows {direction} rows ({before:.0f} rows up before)")
            t.settle()


def play(t):
    t.set_world("flat-2d")
    scrollbar(t)
    wheel(t)
