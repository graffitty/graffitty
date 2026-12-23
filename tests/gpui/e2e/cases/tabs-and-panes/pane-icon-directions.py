SETUP = {"client": '[effects]\nprofile = "off"\n'}  # Typing would move the camera.


def play(t):
    t.labelled_tabs("DIRECTIONS")
    t.set_physics(False)
    source, rect = t.state()["pane"], t.rect
    pid = t.pid(source)
    for tiled in (True, False):
        t.set_tiling(tiled)
        for axis, icon, first, second in ((0, "split_right", "right", "left"), (1, "split_down", "below", "above")):
            for click, side in (("left", first), ("right", second)):
                t.say(f"{'Tiled' if tiled else 'Floating'}: {click}-click opens a pane {side}")
                t.action("FitToMainView")
                t.settle()
                before = t.tab_panes()
                added = opened(t, source, icon, click)
                if not t.check(added, f"A {click}-click on {icon} opens a pane"):
                    continue
                t.check(sorted(t.tab_panes()) == sorted([*before, added]), "It opens exactly one pane")
                centre = lambda p: rect(p)[axis] + rect(p)[axis + 2] / 2
                away = (centre(added) - centre(source)) * (1 if click == "left" else -1)
                t.check(away > 1, f"The new pane is {side} ({away:.0f} px)")
                t.check(not [e for e in t.elements() if "menu" in e.name], "No title menu opens")
                t.check(t.tab_layout()["enabled"] == tiled, "The tab keeps its tiling")
                t.shot(f"{'tiled' if tiled else 'floating'}-{side}")
                t.action("ClosePane")
                t.wait(lambda: t.state()["closing"] or added not in t.tab_panes(), "Close acts", quiet=True)
                if t.state()["closing"]:
                    t.keys("enter")
                t.wait(lambda: t.tab_panes() == before, "The new pane closes", quiet=True)
                t.settle()
    t.check(t.pid(source) == pid, "The first shell is the same process")


def opened(t, source, icon, click):
    before = t.tab_panes()
    t.move(t.find(f"pane-header-{source}").at(.6))
    t.wait(lambda: any(n == icon for n, _ in t.state()["hits"]["headers"].get(f"pane-header-{source}", [])), f"The title bar shows {icon}", quiet=True)
    t.click(t.button(f"pane-header-{source}", icon), button=click)
    for _ in range(8):
        t.settle()
        if new := [p for p in t.tab_panes() if p not in before]:
            t.settle()
            return new[0]
