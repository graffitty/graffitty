def play(t):
    t.labelled_tabs("ALPHA")
    alpha = t.state()["pane"]

    def opens_beside(label):
        before = t.tab_panes()
        t.header(alpha, "split_right")
        t.wait(lambda: len(t.tab_panes()) == len(before) + 1, f"{label}: a terminal opens in the same tab")
        opened = next(p for p in t.tab_panes() if p not in before)
        state = t.settle()
        a, b = state["rects"][f"t{alpha}"], state["rects"][f"t{opened}"]
        t.check(b[0] >= a[0] + a[2] and abs(a[1] - b[1]) < 1, f"{label}: it splits to the right, both title bars showing")
        t.check(state["pane"] == opened, f"{label}: it has the keyboard")
        return opened

    t.say("In ALPHA's title bar, click Split right")
    second = opens_beside("From ALPHA")
    t.check(not any(int(p) >= 2**52 for p in t.state()["panes"]), "No chromium opens")
    t.say("Type in the new pane")
    t.run("echo NEWWINDOW $$", second, "NEWWINDOW")
    t.check("NEWWINDOW" not in t.text(alpha), "What is typed goes to the new pane, not ALPHA")
    pid = t.pid(second)
    t.check(pid and pid != t.shells[alpha], "It has a shell of its own")
    title = t.state()["metadata"][str(second)]["title"]
    t.check(t.titles() == [title], f"The automatic tab follows the focused new pane ({t.titles()})")
    t.say("In ALPHA's title bar, split again while the second pane is focused")
    third = opens_beside("From the unfocused ALPHA pane")
    t.say("Close the third pane")
    t.header(third, "close")
    t.wait(lambda: t.state()["closing"] or third not in t.tab_panes(), "Close acts on the third pane", quiet=True)
    if t.state()["closing"]:
        t.keys("enter")
    t.wait(lambda: sorted(t.tab_panes()) == sorted([alpha, second]), "ALPHA and the second pane remain")
    t.same_shells()
    t.check(t.pid(second) == pid, "The second pane keeps its shell")
    t.settle()
    t.move(t.find(f"pane-header-{second}").at(.6))
    t.wait(lambda: any(n == "chromium" for n, _ in t.state()["hits"]["headers"][f"pane-header-{second}"]),
           "The Chromium icon stays in the title bar", 3)
