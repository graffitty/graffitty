from _merge import content, same, shown, two_floating_panes

SETUP = {"client": '[effects]\nprofile = "off"\n'}


def play(t):
    bravo = two_floating_panes(t)
    alpha_tab, charlie_tab = t.order()
    alpha = next(p for p in t.tab_panes(alpha_tab) if p != bravo)
    placed, grid = t.rect(bravo), t.state()["panes"][str(bravo)]
    size = [grid[k] for k in ("columns", "rows")]
    grip = lambda: t.find(f"pane-header-{bravo}").at(.2)

    def hover():
        t.move(grip())
        t.press()
        slot = t.find(f"tab-slot-{charlie_tab}").bounds
        t.move((slot[0] + slot[2] / 2, slot[1] + slot[3] / 2), seconds=1.)
        early = t.state()["tab"]
        t.wait(lambda: t.state()["tab"] == charlie_tab, "Holding over CHARLIE's tab opens it", 3)
        t.check(early == alpha_tab, "It opens after a hold, not at once")
        now = t.find(f"tab-slot-{charlie_tab}").bounds
        t.check(same(now[:2], slot[:2], 2), "CHARLIE's tab does not slide away from the pointer")

    t.say("Drag BRAVO's title bar onto the middle of CHARLIE's tab and hold")
    hover()
    t.shot("preview")
    t.say("Press Escape, then release")
    t.keys("escape")
    t.release()
    t.settle()
    t.check(t.titles() == ["BRAVO", "CHARLIE"] and shown(t) == "BRAVO", f"The first tab shows again ({t.titles()}, {shown(t)})")
    t.check(sorted(t.tab_panes(alpha_tab)) == sorted([alpha, bravo]), "It holds both panes")
    t.check(same(t.rect(bravo), placed), f"BRAVO is where it was ({placed} -> {t.rect(bravo)})")

    t.say("Drag BRAVO onto CHARLIE again and hold until CHARLIE opens")
    hover()
    t.say("Move down into CHARLIE's content, lower right, and release")
    plain = t.capture()
    t.move(content(t, .55, .6), seconds=1.)
    drop = t.at
    outline = [drop[0] - placed[2] * .1, drop[1] - 10, placed[2], placed[3]]
    t.soon(lambda: t.changed(plain, outline, by=4) > .02, "A preview of BRAVO follows the pointer")
    t.shot("move-here")
    t.release()
    t.wait(lambda: bravo in t.tab_panes(charlie_tab) and len(t.tab_panes(charlie_tab)) == 2, "BRAVO moves into CHARLIE's tab")
    t.settle()
    t.shot("moved")
    t.check(t.titles() == ["ALPHA", "BRAVO"], f"The tabs are named after their focused panes ({t.titles()})")
    t.check(t.tab_panes(alpha_tab) == [alpha], "ALPHA's tab holds only ALPHA")
    t.check(t.state()["tab"] == charlie_tab and t.state()["pane"] == bravo, "BRAVO has the keyboard")
    now = t.rect(bravo)
    t.check(same(now[2:], placed[2:]), "BRAVO keeps its size")
    box = t.box(bravo)
    t.check(box[0] < drop[0] < box[0] + box[2] and 0 <= drop[1] - box[1] < 34, f"Its title bar is under the pointer ({drop}, {box})")
    grid = t.state()["panes"][str(bravo)]
    t.check([grid[k] for k in ("columns", "rows")] == size, "Its columns and rows are the same")
    t.run("echo pid-$$", bravo, f"pid-{t.shells[bravo]}")
    t.same_shells()
