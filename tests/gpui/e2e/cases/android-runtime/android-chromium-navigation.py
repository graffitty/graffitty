"""The simulated case's steps on the real app, then what only Android has: a page's
field with the real keyboard, typing Korean, and the room the keyboard takes.
Not covered: which decoder a real phone uses."""
import runpy
from pathlib import Path

from _browser import Page, calm
from _phone import Gboard, add_korean
from _touch import released
from _page import INPUTS, Browser, serve

TIMEOUT = 480
simulated = runpy.run_path(str(Path(__file__).parents[1] / "android-simulated/chromium-navigation.py"))


def play(t):
    add_korean(t)
    owner = t.state()["pane"]
    plain, blue, red = (simulated[name] for name in ("PLAIN", "BLUE", "RED"))
    site = serve(t, inputs=INPUTS, first=plain.format("First", blue), second=plain.format("Second", red))
    typed, keys = t.type, t.keys
    # Android's `input` types ASCII only; the shared steps also type Korean.
    t.type = lambda text, enter=False: typed(text, enter) if text.isascii() else (straight_text(t, text))
    # The address bar is an Android text field: Ctrl+A selects all in it.
    t.keys = lambda combo: t.key("CTRL_LEFT", "A") if combo == "cmd+a" else keys(combo)
    # Beside a terminal the page is a strip: its small button lies under the divider's
    # 22 points for fingers. So the browser gets the whole width once it is there.
    t.gft("pane", "list")  # Learns the shell's access.
    ready = Browser.ready
    def wide(browser):
        ready(browser)
        page = Page(t, browser.pane)
        page.owner = owner
        page.fit()
    Browser.ready = wide
    try:
        simulated["use"](t, t, site, owner)
    finally:
        t.type, t.keys, Browser.ready = typed, keys, ready

    t.say("The real keyboard in a page's field")
    t.set_tiling(True)  # A new floating pane can open outside the view.
    calm(t)
    page = Page.open(t, owner, f"{site}/inputs.html")
    t.tap(page.at(280, 115))
    page.tells("A tap puts the keyboard in the page's input", focus="i")
    board = Gboard(t).open()
    t.check(t.state()["pane"] == page.pane, "The browser keeps the focus while the keyboard opens")
    board.korean()
    board.tap("ㅎㅏㄴㄱㅡㄹ ")
    page.tells("Korean from the keyboard arrives whole", text="한글 ", seconds=10)
    board.english()
    board.tap("ok⌫")
    page.tells("So do letters and Delete", text="한글 o", seconds=10)
    t.shot("typed-in-page")
    board.close()
    page.close()
    released(t, owner)


def straight_text(t, text):
    from harness import Test
    Test.type(t, text)
