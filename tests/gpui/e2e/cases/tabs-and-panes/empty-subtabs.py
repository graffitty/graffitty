"""Empty subtabs of a second monitor window have a title, and the keyboard goes through them.

GPUI only: it has no shared scenario.

Not covered: dragging tabs past an empty subtab, two real monitors."""

SETUP = {"client": '[effects]\nprofile = "off"\n'}


def play(t):
    t.open_tabs(2)
    main = t.windows()[0]["id"]
    t.say("Give the workspace a second window")
    t.menu("Multi-Monitor")
    t.window = t.wait(lambda: next((w["id"] for w in t.windows() if w["id"] != main), None), "The form opens")
    t.wait(lambda: t.has("monitor-enabled"), "It shows the monitors", quiet=True)
    t.click("monitor-enabled")
    t.click("monitor-apply")
    t.wait(lambda: sum(w["desktop"] for w in t.windows()) == 2 and len(t.windows()) == 2, "The second window opens", 15)
    t.window = next(w["id"] for w in t.windows() if w["id"] != main)
    t.settle()

    slots = lambda: sorted((e for e in t.elements() if e.shown and e.path[-1].startswith("empty-slot-")), key=lambda e: e.bounds[0])
    chosen = lambda: t.state()["empty_slot"]
    t.wait(lambda: len(slots()) == 2, f"It has an empty subtab for each tab ({len(slots())})")
    t.check(chosen() is not None, "One of them is shown")
    picture = t.capture()
    t.shot("empty-subtabs")
    for slot in slots():
        x, y, w, h = slot.bounds
        label = t.pixels(picture, (x + 8, y + 6, min(w, 60) - 8, h - 14)).convert("L")
        low, high = label.getextrema()
        t.check(high - low > 90, f"It has a visible title ({high - low})")

    t.say("Step through them with the keyboard")
    first = chosen()
    t.action("NextTab")
    t.wait(lambda: chosen() not in (None, first), "Next Tab shows the other one")
    other = chosen()
    t.action("NextTab")
    t.wait(lambda: chosen() == first, "Next Tab comes around to the first")
    t.action("PreviousTab")
    t.wait(lambda: chosen() == other, "Previous Tab goes back")
    t.action("SelectTab1")
    one = t.settle()["empty_slot"]
    t.action("SelectTab2")
    t.wait(lambda: chosen() not in (None, one), "The number keys choose them too")

    t.say("Choose one with the mouse")
    t.click(slots()[0])
    t.wait(lambda: chosen() == one, "A click shows the first one")
