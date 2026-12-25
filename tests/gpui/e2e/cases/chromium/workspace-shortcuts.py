"""Which shortcuts a focused page leaves to the workspace.

GPUI only: it has no shared scenario.

Not covered: Ctrl+Shift+T and Ctrl+Shift+W on Windows and Linux."""
from _page import Browser, serve

SETUP = {"client": '[effects]\nprofile = "off"\n[bindings]\nNewTab = ["Cmd+T", "Cmd+R"]\n'}


def play(t):
    site = serve(t, one="<!doctype html><title>Page one</title>")
    browser = Browser.open(t, t.state()["pane"], f"{site}/one.html")
    tabs = lambda: len(t.order())
    focus = lambda: t.wait(lambda: t.state()["pane"] == browser.pane, "The page has the keyboard", quiet=True)
    home = t.state()["tab"]
    focus()

    t.say("A shortcut from the settings works over a page")
    before = tabs()
    t.keys("cmd+r")
    t.wait(lambda: tabs() == before + 1, "Cmd+R opens a workspace tab, as configured")
    t.check(len(browser.pages()) == 1, "The browser has one page tab")
    t.select_tab(t.order().index(home))
    t.settle()
    focus()

    t.say("A built-in one both have belongs to the page")
    t.keys("cmd+t")
    t.wait(lambda: len(browser.pages()) == 2, "Cmd+T opens a page tab", 20)
    t.check(tabs() == before + 1, "The workspace has no other tab")

    t.say("The one with Shift belongs to the workspace")
    t.settle()
    t.keys("cmd+shift+w")
    t.wait(lambda: t.state()["closing"] or len(t.windows()) == 0, "Cmd+Shift+W asks to close the window")
    t.check(len(browser.pages()) == 2, "Both page tabs are still there")
    t.keys("escape")
