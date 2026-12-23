"""Hold a message, Select All and Copy it; do the same in the log; then dismiss both.

GPUI draws its own Copy / Select All menu and its own log viewer, in place of Android's.
Not covered: translated titles, and the shared spec's focus error on a footer button, which GPUI
does not have."""
import runpy
from pathlib import Path

from _touch import clipboard, released

SHARED = runpy.run_path(str(Path(__file__).parents[1] / "android-simulated/messages-copy.py"))
SETUP = {"client": SHARED["SETUP"]["client"]}
COPY, SELECT_ALL = "text-menu-0", "text-menu-1"


def copy_all(t, view, what):
    """Hold a word, then use the menu that opens. Returns what the clipboard got."""
    clipboard(t, "BEFORE")
    x, y, w, h = t.find(view).visible
    t.tap((x + 40, y + min(h / 2, 12)), hold=.8)
    t.wait(lambda: t.has(COPY) and t.has(SELECT_ALL), f"Holding a word in {what} opens Copy and Select All")
    t.shot(f"{what.split()[-1]}-menu")
    t.tap(SELECT_ALL)
    t.wait(lambda: not t.has(SELECT_ALL), "Select All selects everything, so only Copy stays")
    t.tap(COPY)
    t.wait(lambda: clipboard(t) != "BEFORE" and not t.has(COPY), "Copy takes it and closes the menu")
    return clipboard(t).strip()


def play(t):
    pane = t.state()["pane"]
    t.allow_message("Clipboard 한글 test")
    t.say("Raise a warning with Korean text")
    t.menu("Refused setting")
    t.wait(lambda: t.has("message-history"), "The Messages panel opens")
    t.settle(30)
    entry = t.state()["messages"][-1]
    whole = f"Warning: {entry['text']}"
    t.say("Copy it by touch")
    copied = copy_all(t, "message-history", "the message")
    t.check("Clipboard 한글 test" in copied and copied == whole, f"The complete Unicode message is copied ({copied!r})")
    t.say("Open the log")
    t.tap("open-log")
    t.wait(lambda: t.has("close-log"), "Open log opens a viewer in the app")
    t.settle(30)
    x, y, w, h = t.find("close-log").bounds
    size = t.state()["size"]
    t.check(x >= 0 and x + w <= size[0] and y + h <= size[1], "Its OK button is on screen")
    copied = copy_all(t, "graffitty-log", "the log")
    t.check("Clipboard 한글 test" in copied, f"The log can be selected and has the message ({len(copied)} characters)")
    t.tap("close-log")
    t.wait(lambda: not t.has("close-log"), "OK closes it")
    t.check(len(t.state()["messages"]) == 1, "Opening and closing it reports nothing new")
    t.say("Dismiss the messages")
    t.tap("dismiss-messages")
    t.wait(lambda: not t.has("message-history"), "Dismiss closes the panel")
    clipboard(t, "DISMISSED")
    t.keys("ctrl+shift+c")
    t.check(clipboard(t) == "DISMISSED", "Dismissed messages no longer take the copy shortcut")
    t.type("ALIVE")
    t.wait(lambda: "ALIVE" in t.text(pane), "The keyboard is back in the terminal")
    released(t, pane)
