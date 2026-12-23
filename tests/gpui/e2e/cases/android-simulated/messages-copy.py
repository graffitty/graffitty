from _touch import clipboard, released

# A menu item the app refuses: its warning repeats the value, so it holds Korean.
SETUP = {"args": ["--touch-controls"], "client": """
[[menu.items]]
label = "View::Refused setting"
action = "SetWorldSetting"
world = "flat-2d"
setting = "nothing"
value = "Clipboard 한글 test"
"""}


def play(t):
    pane = t.state()["pane"]
    t.allow_message("Clipboard 한글 test")
    t.say("Raise a warning with Korean text")
    t.menu("Refused setting")
    t.wait(lambda: t.has("message-history"), "The Messages panel opens")
    t.settle()
    entry = t.state()["messages"][-1]
    t.say("Tap the messages, then copy")
    clipboard(t, "BEFORE")
    t.tap("message-history")
    t.keys("cmd+c")
    # Where in the source it comes from is only in the log.
    expected = f"Warning: {entry['text']}"
    copied = clipboard(t)
    t.check("Clipboard 한글 test" in copied and copied.strip() == expected, f"Copy takes the complete Unicode message ({copied!r})")
    t.say("Dismiss them and copy again")
    t.tap("dismiss-messages")
    t.wait(lambda: not t.has("message-history"), "Dismiss closes the panel")
    clipboard(t, "DISMISSED")
    t.keys("cmd+c")
    t.check(clipboard(t) == "DISMISSED", "Dismissed messages no longer take the copy shortcut")
    t.type("ALIVE")
    t.wait(lambda: "ALIVE" in t.text(pane), "The keyboard is back in the terminal")
    released(t, pane)
