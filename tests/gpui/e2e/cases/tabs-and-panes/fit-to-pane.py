import math


def play(t):
    frame = lambda: t.state()["view"]

    def far(a, b):
        """How far apart two views are, in screen pixels at the window's corners."""
        size = t.state()["size"]
        return max(math.dist([a["x"] + a["scale"] * x, a["y"] + a["scale"] * y], [b["x"] + b["scale"] * x, b["y"] + b["scale"] * y])
                   for x in (0, size[0]) for y in (0, size[1]))

    def watch(press, label):
        """Press, then follow the view to rest: it must glide, never jump."""
        for _ in range(6):
            states, gap = t.follow(press)
            t.settle()
            if gap < .1:
                break
            # The Mac stalled, so go back and watch it again.
            press()
            t.settle()
        else:
            t.need(False, f"{label} could be watched without a stall")
        seen = [state["view"] for state in states]
        start, end = seen[0], frame()
        whole = far(start, end)
        steps = [far(a, b) / max(whole, 1) for a, b in zip(seen, seen[1:])]
        between = sum(far(start, v) > 2 and far(end, v) > 2 for v in seen)
        t.check(whole > 5 and steps[0] < .5, f"{label} starts without snapping")
        t.check(between >= 3, f"{label} moves through intermediate views")
        t.check(max(steps) < .5, f"{label} never jumps")
        return end

    key = lambda label: watch(lambda: t.keys("cmd+enter"), label)
    grip = lambda pane: t.find(f"pane-header-{pane}").at(.25, .5)

    def title(pane, label):
        t.move(grip(pane))
        return watch(lambda: t.double_click(grip(pane)), label)

    def pan(dx, dy):
        x, y = t.find("terminal-surface-%d" % t.state()["pane"]).at()
        t.drag((x, y), (x + dx, y + dy), button="right")
        return t.settle()["view"]

    def overview():
        left, top, width, height = t.state()["area"]
        t.move(left + width / 2, top + height / 2)
        t.pinch(1 / 3.5 / t.state()["view"]["scale"])
        t.settle()

    def middle(pane, label):
        x, y, w, h = t.box(pane)
        left, top, width, height = t.state()["area"]
        off = math.dist((x + w / 2, y + h / 2), (left + width / 2, top + height / 2))
        t.check(off < 3, f"{label} ({off:.1f} px off centre)")

    same = lambda a, b, message: t.check(far(a, b) < 1, f"{message} ({far(a, b):.2f} px off)")

    alpha = t.state()["pane"]
    pids = {alpha: t.pid(alpha)}
    t.say("First launch: with no earlier view, fit zooms out to 30%")
    startup, rects = frame(), t.state()["rects"]
    key("The first zoom out")
    x, y, w, h = t.box(alpha)
    area = t.state()["area"]
    part = max(w / area[2], h / area[3])
    t.check(abs(part - .3) < .01, f"The pane fits 30% of the window ({part:.3f})")
    middle(alpha, "It is centred below the tab bar")
    t.check(t.state()["rects"] == rects, "Only the view changes, not the pane")
    t.shot("first-zoom-out")
    same(title(alpha, "Double-clicking the title"), startup, "The title returns to the view the shortcut saved")
    title(alpha, "Double-clicking the title again")
    same(key("The shortcut"), startup, "The shortcut returns to the view the title saved")

    t.say("One pane: fit, then return to the same overview")
    overview()
    initial = pan(80, -45)
    fitted = key("Fitting the only pane")
    same(fitted, startup, "A pane that fills Main View fits as Main View")
    t.shot("fit-only-pane")
    same(key("Restoring the only pane"), initial, "It returns to the exact view")
    t.action("FitToMainView")
    t.settle()

    t.say("Three panes: ALPHA on the left, BETA above GAMMA on the right")
    t.header(alpha, "split_right")
    t.wait(lambda: len(t.tab_panes()) == 2, "BETA opens", quiet=True)
    beta = t.settle()["pane"]
    t.header(beta, "split_down")
    t.wait(lambda: len(t.tab_panes()) == 3, "GAMMA opens", quiet=True)
    gamma = t.settle()["pane"]
    pids.update({pane: t.pid(pane) for pane in (beta, gamma)})
    t.click(t.find(f"terminal-surface-{beta}"))
    t.wait(lambda: t.state()["pane"] == beta, "BETA has the keyboard")
    t.settle()
    words, rects = t.text(beta), t.state()["rects"]
    overview()
    initial = pan(95, -50)
    fitted = key("Fitting BETA")
    middle(beta, "The smaller pane is centred")
    t.shot("fit-beta")
    t.move(700, 500)
    same(key("Restoring BETA"), initial, "Moving the pointer keeps the saved view")
    same(title(beta, "The title fits BETA"), fitted, "The title and the shortcut frame BETA the same")
    same(key("The shortcut after the title"), initial, "The shortcut restores the view the title saved")
    title(beta, "The title fits BETA again")
    same(title(beta, "The title restores BETA"), initial, "Repeating returns to the exact view")
    for how in ("pan", "zoom"):
        t.say(f"A {how} by hand starts a new pair")
        key(f"Fitting before the {how}")
        if how == "pan":
            manual = pan(100, 55)
        else:
            t.move(t.find(f"pane-{beta}"))
            t.pinch(.7)
            manual = t.settle()["view"]
        same(key(f"Fitting after the {how}"), fitted, f"The {how} drops the old view to return to")
        same(key(f"Restoring after the {how}"), manual, f"It returns to the view the {how} made")

    t.say("Press again before the fit ends: it turns back")
    initial, whole = frame(), far(frame(), fitted)
    for _ in range(6):
        t.keys("cmd+enter")
        before = frame()
        while far(initial, before) < 10:
            before = frame()
        states, gap = t.follow(lambda: t.keys("cmd+enter"))
        if far(initial, before) < whole * .8 and gap < .1:
            break
        t.settle()  # The Mac stalled past the turning point: start over.
        if far(frame(), initial) > 1:
            t.keys("cmd+enter")
            t.settle()
    else:
        t.need(False, "The second press came during the fit")
    seen = [state["view"] for state in states]
    t.check(far(before, seen[1]) < whole * .4, "It turns back without a snap")
    t.check(any(far(before, v) > 2 and far(initial, v) > 2 for v in seen[1:]), "It glides back from where it was")
    t.check(max(far(initial, v) for v in seen) < whole, "It never reaches the fitted view")
    t.settle()
    same(frame(), initial, "It ends at the view it started from")
    t.wait(lambda: not t.state()["moving"], "Nothing moves later", quiet=True)
    same(frame(), initial, "The dropped fit does not take over later")
    t.check(t.state()["pane"] == beta, "BETA keeps the keyboard")
    t.check(t.state()["rects"] == rects and t.has(f"pane-{gamma}"), "The layout is unchanged")
    t.check(all(t.pid(p) == pid for p, pid in pids.items()), "Every shell is the same process")
    t.check(t.text(beta) == words, "The shortcut types nothing into the terminal")
