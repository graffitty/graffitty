# A menu item the app refuses: its warning repeats the value, so it holds Korean.
SETUP = {"client": """
[[menu.items]]
label = "View::Refused setting"
action = "SetWorldSetting"
world = "flat-2d"
setting = "nothing"
value = "Clipboard 한글 test"

[effects]
profile = "off"
"""}


def play(t):
    pane, area = t.state()["pane"], t.state()["area"]
    clipboard = lambda **text: t.ask("clipboard", **text)["text"]
    t.allow_message("Clipboard 한글 test")
    t.say("Show a message with Korean text")
    t.menu("Refused setting")
    t.wait(lambda: t.has("message-history"), "The Messages panel opens")
    t.settle()
    now = t.state()["area"]
    t.check(now[3] < area[3] and now[2] == area[2], "It takes its own row under the terminal")
    panel = t.find("message-history").bounds
    t.check(all(t.find(n).bounds[0] >= panel[0] + panel[2] - 1 for n in ("open-log", "dismiss-messages")), "Open log and Dismiss sit beside the text")
    entry = t.state()["messages"][-1]
    everything = f"Warning: {entry['text']}"
    t.shot("messages")

    t.say("Click the messages, then copy")
    clipboard(text="NOT_COPIED")
    t.click("message-history")
    t.keys("cmd+c")
    t.check(clipboard() == everything and "Clipboard 한글 test" in everything, f"Every message is copied ({clipboard()!r})")

    t.say("Double-click a word, then copy")
    copied = {}
    # The font is proportional: step along the line until the word is hit.
    for step in range(4, int(panel[2]), 14):
        clipboard(text="NOT_COPIED")
        t.move(panel[0] + step, panel[1] + 12, seconds=.02)
        t.click(t.at, clicks=2)
        t.keys("cmd+c")
        copied[step] = clipboard()
        if copied[step] == "한글":
            break
    t.check("Clipboard" in copied.values(), f"Only the selected word is copied ({sorted(set(copied.values()))[:6]})")
    t.check(copied[step] == "한글", "So is a Korean word")
    several = [c for c in copied.values() if sum(any(map(str.isalnum, part)) for part in c.split()) > 1]
    t.check(not several, f"Never more than one word ({several or 'none'})")
    t.shot("word")

    t.click(t.at, clicks=3)
    t.keys("cmd+c")
    t.check(clipboard() == everything, "The third nearby press selects the line")
    t.press(clicks=4)
    t.move(t.at[0] + 22, t.at[1], seconds=.1)
    t.release(clicks=4)
    clipboard(text="NOT_COPIED")
    t.keys("cmd+c")
    t.check(clipboard() not in ("NOT_COPIED", everything) and clipboard() in everything,
            f"The fourth press drags by characters ({clipboard()!r})")

    t.say("Dismiss the messages, then copy")
    t.click("dismiss-messages")
    t.wait(lambda: not t.has("message-history"), "Dismiss closes the panel")
    clipboard(text="DISMISSED")
    t.keys("cmd+c")
    t.check(clipboard() == "DISMISSED", "The closed panel does not take the copy shortcut")
    t.settle()
    t.check(t.state()["area"] == area, "The terminal gets its space back")
    t.type("ALIVE")
    t.wait(lambda: "ALIVE" in t.text(pane), "The keyboard is back in the terminal")
