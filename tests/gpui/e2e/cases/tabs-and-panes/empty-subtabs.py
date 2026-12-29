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
    # Two windows, however many displays this computer has.
    t.click("monitor-count")
    t.keys("cmd+a")
    t.keys("2")
    t.keys("enter")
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

    t.say("Choose an empty slot by command number")
    t.keys("ctrl+a")
    t.keys("1")
    t.keys("enter")
    t.wait(lambda: chosen() == one, "Number 1 includes the empty first slot")
    initial = t.settle()["view"]["scale"]
    t.move((450, 340))
    t.pinch(.7)
    saved = t.settle()["view"]
    saved_navigation = t.state()["navigation"]
    t.check(saved["scale"] < initial * .9, "An empty slot can zoom")
    t.capture().save(t.folder / "empty-zoom.png")
    t.shots.append("empty-zoom.png")
    t.action("SelectTab2")
    t.wait(lambda: chosen() not in (None, one), "The second slot is shown")
    t.check(abs(t.settle()["view"]["scale"] - saved["scale"]) > .05, "Empty slots have separate cameras")

    t.say("Choose one with the mouse")
    t.click(slots()[0])
    t.wait(lambda: chosen() == one, "A click shows the first one")
    restored = t.settle()["view"]
    t.check(all(abs(saved[k] - restored[k]) < .01 for k in ("x", "y", "scale")), "The empty camera returns")

    t.action("ShowAllTabs")
    t.wait(lambda: t.has("tab-result-1"), "Both empty Main Views are listed")
    t.type("-")
    t.settle()
    t.need(t.has("tab-result-1") and not t.has("tab-result-2"), "A dash finds both empty Main Views")
    t.shot("dash")
    t.click("tab-result-1")
    t.wait(lambda: chosen() not in (None, one), "The second search hit selects its own slot")
    t.action("SelectTab1")
    t.wait(lambda: chosen() == one, "The first slot is shown again")
    t.settle()

    t.say("Swap views, stop Multi-Monitor and start again")
    t.click(slots()[0], button="right")
    t.click("empty-slot-menu-0")
    t.wait(lambda: t.state()["tab"] == one[0], "The second window takes the populated slot")
    t.window = main
    t.wait(lambda: chosen() == one, "The primary takes the empty slot")
    t.check(t.settle()["navigation"] == saved_navigation, "The empty camera follows its slot")
    def toggle():
        t.window = main
        t.ask("activate")
        t.menu("Multi-Monitor")
        t.window = t.wait(lambda: next((w["id"] for w in t.windows() if not w["desktop"]), None), "The form opens")
        t.wait(lambda: t.has("monitor-enabled"), "The control appears", quiet=True)
        t.click("monitor-enabled")
        t.click("monitor-apply")
        t.window = main
    toggle()
    t.wait(lambda: len(t.windows()) == 1, "Only the primary remains")
    toggle()
    t.wait(lambda: len(t.windows()) == 2 and all(w["desktop"] for w in t.windows()), "Both views reopen")
    t.wait(lambda: chosen() == one, "The primary keeps the swapped slot")
    t.window = next(w["id"] for w in t.windows() if w["id"] != main)
    t.wait(lambda: t.state()["tab"] == one[0], "The new peer keeps the populated slot")

    t.window = main
    t.ask("activate")
    t.settle()
    t.click(slots()[0], button="right")
    t.click("empty-slot-menu-0")
    t.wait(lambda: t.state()["tab"] == one[0], "The primary takes its original slot")
    toggle()
    t.wait(lambda: len(t.windows()) == 1, "The empty secondary closes")
    toggle()
    t.wait(lambda: len(t.windows()) == 2 and all(w["desktop"] for w in t.windows()), "The empty secondary reopens")
    t.window = next(w["id"] for w in t.windows() if w["id"] != main)
    t.wait(lambda: chosen() == one, "The secondary returns to its empty slot")
    t.check(t.settle()["navigation"] == saved_navigation, "The closed secondary's empty camera survives a restart")
