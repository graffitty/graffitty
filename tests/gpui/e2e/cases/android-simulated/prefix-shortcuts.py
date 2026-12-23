from _touch import KEYBOARD, TOUCH, key, key_look, relaunch, released

SETUP = TOUCH


def play(t):
    pane = t.state()["pane"]
    line = lambda: t.state()["command"]
    t.keys("ctrl+a")
    t.soon(lambda: t.state()["prefix"], "Ctrl+A arms the prefix on a hardware keyboard")
    t.keys("escape")
    t.soon(lambda: not t.state()["prefix"], "Escape cancels it")

    t.say("The key strip's Ctrl, then letters from the on-screen keyboard")
    t.tap(KEYBOARD)
    t.wait(lambda: t.has("touch-keys"), "The keyboard button opens the key strip")
    t.settle()
    press = getattr(t, "keyboard_letters", lambda: t.type)()  # A phone taps its real keyboard.
    idle = key_look(t, "ctrl")
    key(t, "ctrl")
    t.check(key_look(t, "ctrl") != idle, "A tap arms Ctrl for the next key")
    press("a")
    t.soon(lambda: t.state()["prefix"], "Ctrl and A arm the prefix")
    t.check(key_look(t, "ctrl") == idle, "The prefix uses up the armed Ctrl")
    press("c")
    t.wait(lambda: len(t.order()) == 2 and t.state()["ready"], "A plain C then opens a tab")
    t.soon(lambda: not t.state()["prefix"], "The command ends the prefix")
    # A tab change keeps GPUI's key strip open.
    original = t.settle()["tab"]
    other = next(tab for tab in t.order() if tab != original)
    for letter, tab, message in (("n", other, "Prefix N selects the next tab"), ("p", original, "Prefix P returns to the previous tab")):
        key(t, "ctrl")
        press("a")
        press(letter)
        t.wait(lambda: t.state()["tab"] == tab, message)
        t.settle()
    t.tap(KEYBOARD)
    t.wait(lambda: not t.has("touch-keys"), "The keyboard button closes the strip")

    t.say("Another prefix and another key, from the settings file")
    relaunch(t, '[prefix]\nkey = "Ctrl+B"\n[bindings]\nNewTab = ["Prefix+X"]\n')
    t.settle()
    t.keys("ctrl+b")
    t.soon(lambda: t.state()["prefix"], "Ctrl+B arms the configured prefix")
    t.keys("x")
    t.wait(lambda: len(t.order()) == 3 and t.state()["ready"], "Its X opens a tab")
    t.soon(lambda: not t.state()["prefix"], "The command ends the prefix again")
    focused = t.settle()["pane"]
    t.keys("ctrl+b")
    t.keys("9")
    t.soon(lambda: line()["open"] and line()["text"] == "9", "A digit opens the command line")
    t.keys("backspace")
    t.soon(lambda: line()["open"] and line()["text"] == "", "Backspace edits the number")
    t.keys("escape")
    t.check(not t.state()["prefix"] and not line()["open"], "Escape cancels")
    t.keys("ctrl+b")
    t.keys("9")
    t.type("9")
    t.soon(lambda: line()["open"] and line()["text"] == "99", "The digits stay in the line, not the terminal")
    t.keys("enter")
    t.check(t.state()["pane"] == focused, "A tab number that does not exist keeps the focus")
    t.keys("escape")
    t.soon(lambda: not line()["open"], "Escape closes the line")
    t.keys("ctrl+b")
    t.soon(lambda: t.state()["prefix"], "The prefix is armed")
    if getattr(t, "fingers", None):
        t.key("HOME")
        t.wait(lambda: "com.graffitty.client" not in t.focused(), "Home leaves the app", quiet=True)
        t.start_app()
        t.link = t.wait(t._connect, "The app answers again", 20, quiet=True)
        t.check(not t.state()["prefix"], "Leaving the app cancels it")
    else:
        t.ask("deactivate")
        t.soon(lambda: not t.state()["prefix"], "Losing the window's focus cancels it")
        t.ask("activate")
    t.run("printf 'PREFIX_%s\\n' CLEAN", expect="PREFIX_CLEAN")
    t.check(t.text().strip().split("\n")[0].endswith("printf 'PREFIX_%s\\n' CLEAN") and "not found" not in t.text(),
            "No prefix key reached the shell")
    released(t, pane)
