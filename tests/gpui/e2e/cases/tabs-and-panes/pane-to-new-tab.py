import time

from _merge import content, same, shown, two_floating_panes

SETUP = {"client": '[effects]\nprofile = "off"\n[tiling]\nenabled = false\n'}


def play(t):
    bravo = two_floating_panes(t)
    source, charlie = t.order()
    placed = t.rect(bravo)
    grip = lambda: t.find(f"pane-header-{bravo}").at(.2)

    def bar_end():
        x, y = t.find("new").at(1)
        return x + 90, y

    t.say("Drag BRAVO's title bar up onto the tab bar, beside the last tab")
    t.move(grip())
    t.press()
    t.move(content(t, .55, .3), seconds=.8)
    t.check(not same(t.rect(bravo), placed, 20), "In the content, the pane follows the pointer")
    t.move(bar_end(), seconds=1.)
    t.soon(lambda: same(t.rect(bravo), placed), "Over the tab bar, the pane waits where it was")
    first, last = slot(t, source), slot(t, charlie)
    t.shot("placeholder")
    t.say("Move over the gap between the tabs, then back to the end")
    t.move((first[0] + first[2], first[1] + first[3] / 2), seconds=.8)
    t.soon(lambda: slot(t, charlie)[0] > last[0] + 40, "CHARLIE slides right to make room")
    t.wait(lambda: "tabs" not in t.state()["moving"], "The tabs rest", quiet=True)
    still, until = [], time.monotonic() + .6
    while time.monotonic() < until:
        still.append(slot(t, charlie)[0])
    t.check(max(still) - min(still) < 1, "It does not jump back and forth while the pointer is still")
    t.shot("between")
    t.move(bar_end(), seconds=.8)
    t.soon(lambda: abs(slot(t, charlie)[0] - last[0]) < 1, "CHARLIE slides back")
    before = t.state()["layout"]["order"]
    t.release()
    bad, seen = [], set()
    until = time.monotonic() + 10
    # One reading per step: the tab may appear between two.
    while len((state := t.state())["layout"]["order"]) < 3 or state["tab"] in before:
        seen.add(state["tab"])
        if state["tab"] == source and f"t{bravo}" not in state["rects"]:
            bad.append(state["rects"])
        if "tab" in state["moving"]:
            bad.append("tab effect")
        t.need(time.monotonic() < until, "The pane becomes a tab")
    t.check(not bad and seen <= {source}, f"Until then the first tab stays whole, without a tab effect {bad[:2] or ''}")
    t.settle()
    t.shot("new-tab")
    t.check(t.titles() == ["ALPHA", "CHARLIE", "BRAVO"] and shown(t) == "BRAVO", f"BRAVO is a new tab at the end, and selected ({t.titles()})")
    t.check(same(t.rect(bravo), placed), f"BRAVO keeps its position and size ({placed} -> {t.rect(bravo)})")
    t.check(t.tab_panes() == [bravo] and len(t.tab_panes(source)) == 1, "Each tab holds one pane")
    t.run("echo pid-$$", bravo, f"pid-{t.shells[bravo]}")
    t.same_shells()

    t.say("Carry BRAVO over a tiled tab, then back to the tab bar")
    t.select_tab(0)
    t.set_tiling(True)
    t.settle()
    tiled = t.tab_layout()["tiles"]
    t.select_tab(2)
    t.move(grip())
    t.press()
    t.move(t.find(f"tab-slot-{source}").at(), seconds=.8)
    t.wait(lambda: t.state()["tab"] == source, "Holding over ALPHA's tab opens it", 3)
    # The opened tab is compared later, so wait until it is fully drawn.
    look = [t.capture()]
    t.wait(lambda: look.append(t.capture()) or t.changed(look[-2], t.state()["area"], look[-1], by=2) == 0, "The opened tab is drawn", quiet=True)
    plain = look[-1]
    t.move(content(t, .75, .5), seconds=.6)
    x, y, w, h = t.state()["area"]
    half = [x + w / 2 + 20, y + 80, w / 2 - 40, h - 120]
    t.soon(lambda: t.changed(plain, half, by=6) > .5, "A split preview covers half of the tiled tab")
    t.shot("split-preview")
    t.move(bar_end(), seconds=.6)
    t.soon(lambda: t.changed(plain, half, by=2) < .01, "Back on the tab bar, the split preview is gone")
    t.shot("preview-gone")
    t.release()
    t.settle()
    t.check(len(t.order()) == 3, "Three tabs remain")
    t.check(t.tab_layout(source)["tiles"] == tiled and len(t.tab_panes(source)) == 1, "ALPHA's tab was not split")
    t.same_shells()


def slot(t, tab):
    return t.find(f"tab-slot-{tab}").bounds
