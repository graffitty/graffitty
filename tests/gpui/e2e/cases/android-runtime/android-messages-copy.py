"""Hold a message, Select All and Copy it; do the same in the log; then dismiss both.

Android draws the text and selection toolbar. The app owns the dialog.
Not covered: translated titles, and the shared spec's focus error on a footer button, which GPUI
does not have."""
import runpy
import re
import xml.etree.ElementTree as xml
from phone import adb, shell
from pathlib import Path

from _touch import clipboard, released

SHARED = runpy.run_path(str(Path(__file__).parents[1] / "android-simulated/messages-copy.py"))
SETUP = {"client": SHARED["SETUP"]["client"]}


def toolbar():
    """Android's floating action mode is a separate system window."""
    path = "/data/local/tmp/reader-toolbar.xml"
    shell("uiautomator", "dump", "--windows", path, timeout=30)
    buttons = {}
    for node in xml.fromstring(adb("exec-out", "cat", path)).iter("node"):
        label = (node.get("text") or node.get("content-desc") or "").casefold()
        if label in ("copy", "select all", "복사", "모두 선택", "전체 선택"):
            x, y, r, b = map(int, re.findall(r"-?\d+", node.get("bounds")))
            if r > x and b > y:
                action = "copy" if label in ("copy", "복사") else "all"
                buttons[action] = ((x+r)//2, (y+b)//2)
    return buttons


def copy_all(t, view, what):
    """Hold a word, then use the menu that opens. Returns what the clipboard got."""
    clipboard(t, "BEFORE")
    x, y, w, h = t.find(view).visible
    t.tap((x + 40, y + min(h / 2, 12)), hold=.8)
    actions = t.wait(lambda: (a if {"copy", "all"} <= (a := toolbar()).keys() else None),
                     f"Holding a word in {what} opens Android Copy and Select All", 30)
    t.check(not t.keyboard(), "Read-only selection keeps the keyboard closed")
    t.shot(f"{what.split()[-1]}-menu")
    shell("input", "tap", *actions["all"])
    copy = t.wait(lambda: (a.get("copy") if "all" not in (a := toolbar()) else None),
                  "Select All selects everything, so only Copy stays", 30)
    shell("input", "tap", *copy)
    t.wait(lambda: clipboard(t) != "BEFORE" and "copy" not in toolbar(), "Copy closes the toolbar", 30)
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
