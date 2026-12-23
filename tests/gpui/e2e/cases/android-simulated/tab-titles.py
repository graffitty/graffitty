from _touch import TOUCH, new_tab, released, straight, tap_tab

SETUP = TOUCH


def play(t):
    pane, tab = t.state()["pane"], t.state()["tab"]
    t.say("Rename the tab from the shell")
    straight(t, "\"$GRAFFITTY_BIN\" tab rename 'Android 한글'")
    t.wait(lambda: t.titles() == ["Android 한글"], "gft tab rename updates the tab")
    t.say("A program sets its own title")
    t.type("printf '\\033]2;PROGRAM_TITLE\\007'", enter=True)
    t.wait(lambda: "PROGRAM_TITLE" in t.state()["metadata"][str(pane)]["title"], "The program's title arrives")
    t.check(t.titles() == ["Android 한글"], "The manual title survives it")
    new_tab(t)
    tap_tab(t, tab)
    t.check(t.titles()[0] == "Android 한글", f"The title survives switching tabs ({t.titles()})")
    released(t, pane)
