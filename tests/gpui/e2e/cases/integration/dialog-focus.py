"""Dialogs take the keyboard and give it back: About, a settings form with a
draft, the question before closing the window, and Multi-Monitor."""
SETUP = {"client": '[effects]\nprofile = "off"\n'}


def play(t):
    pane, tab = t.state()["pane"], t.state()["tab"]
    pid = t.pid(pane)
    text = lambda: (t.state()["editor"] or {}).get("text")

    def types(word):
        t.run(f"echo {word}-$((40+2))", pane, f"{word}-42")

    t.say("Info")
    for turn in (1, 2):
        t.menu("Info")
        t.wait(lambda: t.has("about-text"), "Info opens")
        t.type("x")
        t.keys("escape")
        t.wait(lambda: not t.has("about-text"), "Escape closes it")
        types(f"info{turn}")
    t.check("$ x" not in t.text(pane), "Typing over it does not reach the terminal")

    t.say("Selection Preferences")
    t.menu("Selection Preferences…")
    t.wait(lambda: t.has("editor-panel"), "The form opens")
    start = t.find("editor-title").at()
    panel = t.find("editor-panel").bounds
    t.drag(start, (start[0] + 60, start[1]))
    t.check(abs(t.find("editor-panel").bounds[0] - panel[0] - 60) < 2, "Dragging the title moves the modal")
    first = text()
    t.keys("cmd+a")
    t.type("Alt")
    t.keys("tab")
    t.wait(lambda: text() != "Alt", "Tab goes to the next field")
    t.keys("shift+tab")
    t.wait(lambda: text() == "Alt", "Shift+Tab goes back to the typed text")

    t.say("Ask to close the window over it")
    t.action("CloseWindow")
    t.wait(lambda: t.state()["closing"], "The question opens")
    t.keys("tab")
    t.check(t.state()["closing"] and text() == "Alt", "Tab moves inside the question")
    t.keys("escape")
    t.wait(lambda: not t.state()["closing"], "Escape answers no")
    t.check(text() == "Alt", "The form still has the typed text")
    t.shot("draft")
    t.click("cancel-rename")
    t.wait(lambda: not t.state()["editor"], "Cancel closes the form")
    t.menu("Selection Preferences…")
    t.wait(lambda: text() == first, "The typed text was not saved")
    t.keys("escape")
    t.wait(lambda: not t.state()["editor"], "Escape closes the form too")
    types("form")

    t.say("Rename a tab, then clear its name")
    start = t.titles()
    def rename():
        t.click(t.find(f"tab-{tab}").at(.3), button="right")
        t.wait(lambda: t.has("title-context-menu-0"), "The tab's menu opens", quiet=True)
        t.click("title-context-menu-0")
        t.wait(lambda: t.state()["editor"], "Rename opens")
        t.keys("cmd+a")
    rename()
    t.type("not this")
    t.keys("escape")
    t.wait(lambda: not t.state()["editor"], "Escape cancels")
    t.check(t.titles() == start, "The tab has its old name")
    rename()
    t.type("Build")
    t.keys("enter")
    t.wait(lambda: t.titles() != start and "Build" in t.titles()[0], "The tab is called Build")
    rename()
    t.keys("backspace")
    t.keys("enter")
    t.wait(lambda: t.titles() == start, "An empty name brings the automatic one back")

    t.say("Multi-Monitor")
    main = t.windows()[0]["id"]
    t.menu("Multi-Monitor")
    t.wait(lambda: len(t.windows()) == 2, "Its window opens")
    t.window = next(w["id"] for w in t.windows() if w["id"] != main)
    t.wait(lambda: t.has("monitor-cancel"), "It shows the monitors", quiet=True)
    t.click("monitor-cancel")
    t.wait(lambda: len(t.windows()) == 1, "Cancel closes it, and opens no other window")
    t.window = None
    types("monitor")

    t.say("Give it a window for each display, or two")
    t.menu("Multi-Monitor")
    t.wait(lambda: len(t.windows()) == 2, "It opens again", quiet=True)
    t.window = next(w["id"] for w in t.windows() if w["id"] != main)
    t.wait(lambda: t.has("monitor-enabled"), "It shows the monitors", quiet=True)
    t.click("monitor-enabled")
    desktops = lambda: sum(w["desktop"] for w in t.windows())
    t.shot("monitors")
    t.click("monitor-apply")
    t.wait(lambda: desktops() >= 2 and len(t.windows()) == desktops(), "Apply opens the others and closes the form", 15)  # One for each display.
    t.window = main
    t.check(t.pid(pane) == pid, "The shell is the same throughout")
