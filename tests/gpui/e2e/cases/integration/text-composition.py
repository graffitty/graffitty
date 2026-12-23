"""Compose Korean, as an input method does, in the terminal, a dialog, the tab
search and the command line. The Mac's own Korean keyboard is not covered."""
from _tty import Tty

SETUP = {"client": '[effects]\nprofile = "off"\n'}


def compose(t, text, commit=False):
    return t.ask("compose", text=text, commit=commit)["candidates"]


def play(t):
    tab, pane = t.state()["tab"], t.state()["pane"]
    tty = Tty(t)

    t.say("Compose in the terminal")
    blank = t.capture()
    place = compose(t, "하")
    t.settle()
    t.check(place and t.changed(blank, tty.box(0, 0, 2, 1)) > .05, "The unfinished syllable shows at the cursor")
    tty.got("", "The program gets nothing yet")
    compose(t, "한", commit=True)
    tty.got("한", "The finished syllable arrives once")

    t.say("Rename the pane in Korean")
    t.action("RenamePane")
    t.wait(lambda: t.state()["editor"], "The dialog opens")
    t.keys("cmd+a")
    compose(t, "하")
    compose(t, "한")
    t.keys("escape")
    t.check(t.state()["editor"], "Escape ends the composition, not the dialog")
    t.keys("cmd+a")
    compose(t, "한글", commit=True)
    t.type(" 1")
    t.check(t.state()["editor"]["text"] == "한글 1", f"The field reads 한글 1 ({t.state()['editor']['text']!r})")
    t.keys("enter")
    t.wait(lambda: not t.state()["editor"] and t.state()["headings"][str(pane)] == "한글 1", "The pane has the Korean name")

    t.say("Find it in the tab search")
    for count in (2, 3):
        t.action("NewTab")
        t.wait(lambda: len(t.order()) == count and t.state()["ready"], "Another tab opens", quiet=True)
        t.settle()
    t.action("ShowAllTabs")
    t.wait(lambda: t.has("tab-result-0"), "The list opens")
    rows = lambda: sum(e.name.startswith("tab-result-") for e in t.elements())
    every = rows()
    compose(t, "하")
    compose(t, "한", commit=True)
    t.wait(lambda: rows() < every, "한 leaves the renamed one")
    t.keys("cmd+z")
    t.wait(lambda: rows() == every, "Undo brings the others back")
    t.keys("cmd+shift+z")
    t.wait(lambda: rows() < every, "Redo hides them again")
    t.shot("tab-search")
    t.keys("enter")
    t.wait(lambda: t.state()["tab"] == tab, "Return opens the found tab")
    t.settle()

    t.say("Undo and redo in the command line")
    text = lambda: t.state()["command"]["text"]
    t.keys("ctrl+a")
    t.type(":")
    t.wait(lambda: t.state()["command"]["open"], "The command line opens")
    for typed in ("n", "e", "w"):
        t.type(typed)
    t.check(text() == "new", "It reads new")
    t.keys("cmd+z")
    before = text()
    t.check(before != "new" and "new".startswith(before), f"Undo takes back typed text ({before!r})")
    t.keys("cmd+shift+z")
    t.check(text() == "new", "Redo brings it back")
    t.keys("escape")
    t.keys("ctrl+a")
    t.type(":")
    t.wait(lambda: t.state()["command"]["open"], "It opens again", quiet=True)
    t.keys("cmd+z")
    t.check(text() == "", "Nothing of the last time can be undone")
    t.keys("escape")
    t.settle()
    t.check(tty.received == "한", f"None of this reached the program ({tty.received!r})")
    tty.finish()
