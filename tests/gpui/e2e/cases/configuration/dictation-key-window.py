"""Client-side Dictation settings open in a window of their own, and the
workspace stays usable beside them. Nothing is saved: a key would go into this
computer's own credential store."""
import sys
import time


def others(t):
    return [w for w in t.windows() if not w["desktop"]]


def workspace(t):
    t.window = next(w["id"] for w in t.windows() if w["desktop"])


def play(t):
    pane = t.state()["pane"]
    t.say("Open the settings")
    t.menu("Client-side Dictation…")
    dialog = t.wait(lambda: next(iter(others(t)), None), "They open in a window of their own")
    if sys.platform == "darwin":
        t.check(dialog["title_buttons"] == [1, False], f"It has a close button only, so window managers let it float ({dialog['title_buttons']})")
    t.window = dialog["id"]
    t.wait(lambda: t.has("dictation-save"), "The form is in it")
    width, height = dialog["bounds"][2:]
    for name in ("dictation-provider-0", "dictation-key", "dictation-cancel", "dictation-server", "dictation-save"):
        x, y, w, h = t.find(name).bounds
        t.check(x >= 0 and y >= 0 and x + w <= width and y + h <= height, f"{name} is whole")
    t.type("not-a-real-key")
    t.shot("window")

    t.say("Work in the terminal meanwhile")
    workspace(t)
    t.check(not t.has("dictation-save"), "Nothing covers the workspace")
    t.type("echo BESIDE-$((40+2))", enter=True)
    t.wait(lambda: "BESIDE-42" in t.text(pane), "The terminal takes typing while the settings are open")
    t.check(len(others(t)) == 1, "The settings stay open")
    t.shot("beside")

    t.say("Choose the menu entry again")
    t.menu("Client-side Dictation…")
    time.sleep(.5)  # A second window would open a moment after the menu closes.
    t.check([w["id"] for w in others(t)] == [dialog["id"]], "There is still one window, the same")

    t.say("Escape closes it")
    t.window = dialog["id"]
    t.keys("escape")
    t.wait(lambda: not others(t), "The window closes")
    workspace(t)
    t.type("echo AFTER-$((40+2))", enter=True)
    t.wait(lambda: "AFTER-42" in t.text(pane), "The terminal has the keyboard again")
