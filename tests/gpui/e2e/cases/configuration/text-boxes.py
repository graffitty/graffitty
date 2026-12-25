"""Text boxes in dialogs take clicks, drags, word keys, undo and a right-click menu.

GPUI only: it has no shared scenario.

Not covered: the native macOS menu, a phone's own text fields."""
import runpy
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parents[1] / "sessions"))
from _defaults import Defaults  # noqa: E402

servers = runpy.run_path(str(Path(__file__).parents[1] / "remote-control/servers-stay-connected.py"))
SETUP = {"client": '[effects]\nprofile = "off"\n'}
WORDS = "alpha beta gamma"


def play(t):
    with Defaults(t) as defaults:
        dialog(t, defaults)
    form(t)


def dialog(t, defaults):
    text = lambda: t.state()["editor"]["text"]
    shows = lambda want, message: t.wait(lambda: text() == want, message, 3)
    t.say("A box of one line")
    t.need(defaults.value("shell") == "", "The first box is empty")
    t.type(WORDS)
    t.keys("alt+left")
    t.type("X")
    shows("alpha beta Xgamma", "Alt+Left jumps a word back")
    t.keys("cmd+z")
    shows(WORDS, "Command+Z undoes the letter")
    t.keys("cmd+shift+z")
    shows("alpha beta Xgamma", "Command+Shift+Z puts it back")
    t.keys("cmd+z")
    left, top, _, height = t.find("editor-text").bounds
    at = lambda x: (left + x, top + height / 2)
    t.click(at(8))
    t.type("Y")
    t.need(text()[0] == "Y" or text()[1] == "Y", f"A click places the caret at the start ({text()!r})")
    t.keys("cmd+z")
    shows(WORDS, "That is undone too")
    t.double_click(at(20))
    t.type("one")
    shows("one beta gamma", "A double click selects the word")
    t.drag(at(8), (left + 300, top + 90))
    t.type("Z")
    t.need(text() in ("Z", "oZ"), f"A drag that ends outside the box selects to its end ({text()!r})")

    t.say("The right-click menu")
    t.click(at(8), button="right")
    t.wait(lambda: t.has("text-menu-panel"), "It opens")
    t.settle()
    t.shot("menu")
    t.click("text-menu-5")
    shows("one beta gamma", "Undo is in it")
    t.click(at(8), button="right")
    t.wait(lambda: t.has("text-menu-panel"), "It opens again", quiet=True)
    t.keys("escape")
    t.wait(lambda: not t.has("text-menu-panel"), "Escape closes the menu")
    t.need(t.has("editor-text"), "The dialog stays open")

    t.say("Another box of the dialog")
    t.need(defaults.value("directory") == "", "It takes the keyboard")
    t.settle()
    t.keys("cmd+z")
    t.need(text() == "", "Undo does not bring back the other box's text")
    t.type("/tmp/" + "long folder name " * 8 + "end")
    long = text()
    t.settle()
    t.shot("long-line")
    x, y, w, h = t.find("editor-text").visible
    t.click((x + w - 12, y + h / 2))
    t.type("!")
    t.need(text().endswith("end!") or text().endswith("en!d"), f"The line scrolls to its end, and a click there lands there ({text()[-8:]!r})")
    t.keys("cmd+z")
    shows(long, "The rest is untouched")

    t.say("A box of several lines")
    t.need(defaults.value("environment") == "", "Environment takes the keyboard")
    t.settle()
    t.type("AB=1\nCD=2\nEF=3")
    t.keys("up")
    t.keys("home")
    t.type("X")
    shows("AB=1\nXCD=2\nEF=3", "Up and Home move between its lines")
    x, y, w, _ = t.find("environment-lines").visible
    t.click((x + w - 10, y + 6))
    t.type("9")
    shows("AB=19\nXCD=2\nEF=3", "A click past the first line's end lands there")
    t.keys("down")
    t.keys("down")
    t.type("".join(f"\nN{n}=0" for n in range(9)))
    t.settle()
    t.shot("several-lines")
    before = text()
    t.click((x + w - 10, y + 60))
    t.type("7")
    t.need(text() != before and text().index("7") > len("AB=19\nXCD=2\nEF=3"), "The box scrolled down with the caret")


def form(t):
    t.say("A server's form")
    servers["first_page"](t)
    t.click("add-server")
    t.wait(lambda: t.has("server-field-1"), "The form opens", quiet=True)
    t.click("server-field-1")
    t.type("alpha beta")

    def look():
        """The box's pixels."""
        x, y, w, h = t.find("server-field-1").bounds
        picture = t.capture(draw=True)
        scale = picture.width / next(win["bounds"][2] for win in t.windows() if win["id"] == t.window)
        return picture.crop([round(n * scale) for n in (x + 4, y + 4, x + w - 4, y + h - 4)]).convert("RGB").tobytes()

    whole = look()
    t.keys("alt+backspace")
    word = look()
    t.need(word != whole, "Alt+Backspace deletes a word")
    t.keys("cmd+z")
    t.wait(lambda: look() == whole, "Command+Z brings it back", 3)
    x, y, w, h = t.find("server-field-1").bounds
    t.click((x + w - 20, y + h / 2), button="right")
    t.wait(lambda: t.has("text-menu-panel"), "A right click opens the menu")
    t.shot("server-menu")
    t.click("text-menu-6")
    t.wait(lambda: look() == word, "Redo is in it", 3)
    t.click("server-field-2")
    t.wait(lambda: look() != word, "Another box takes the keyboard", 3)
    t.click((x + w - 20, y + h / 2))
    t.wait(lambda: look() == word, "A click past the text puts the caret at its end", 3)
    t.click((x + 12, y + h / 2))
    t.wait(lambda: look() != word, "A click on its start puts the caret there", 3)
    t.window = None
