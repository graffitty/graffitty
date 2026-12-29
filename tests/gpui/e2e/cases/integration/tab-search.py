"""Keyboard, selection, dismissal and scrolling in Show All Tabs."""
import time

SETUP = {"client": '[effects]\nprofile = "off"\n'}


def play(t):
    pane = t.state()["pane"]
    t.action("RenamePane")
    t.wait(lambda: t.state()["editor"], "The pane name can be changed")
    t.keys("cmd+a")
    title = "Needle " + "long " * 17 + "unique ending"
    t.type(title)
    t.keys("enter")
    t.wait(lambda: t.state()["headings"][str(pane)] == title, "The pane has a long title")
    for count in range(2, 9):
        t.action("NewTab")
        t.wait(lambda: len(t.order()) == count and t.state()["ready"], "Another tab opens", quiet=True)
    t.settle()
    current = t.state()["tab"]

    def show():
        t.action("ShowAllTabs")
        t.wait(lambda: t.has("tab-menu-search"), "The list opens")

    show()
    t.type("Needle")
    t.wait(lambda: t.has("tab-result-1") and not t.has("tab-result-2"), "The search finds a pane and its tab")
    t.keys("ctrl+enter")
    t.settle()
    t.need(t.has("tab-result-1") and t.state()["tab"] == current, "Modified Enter keeps the list open")
    t.move(t.find("tab-result-1"))
    time.sleep(1)
    t.shot("pane-title")
    field = t.find("tab-menu-search")
    x, y, w, h = field.bounds
    t.click(x + 8, y + h / 2)
    t.type("zzz")
    t.wait(lambda: not t.has("tab-result-0"), "An unmatched prefix hides the results")
    t.drag((x + 8, y + h / 2), (x + w / 2, y + h / 2))
    t.type("Needle")
    t.wait(lambda: t.has("tab-result-1"), "Typing replaces the mouse selection")
    t.click("tab-menu-clear")
    t.wait(lambda: t.has("tab-result-7"), "Clear restores all tabs")
    t.type("z" * 115)
    t.wait(lambda: not t.has("tab-result-0"), "The long query scrolls to its unmatched ending")
    t.settle()
    x, y, w, h = t.find("tab-menu-search").bounds
    t.click(x + w - 31, y + h / 2)
    t.keys("shift+home")
    t.type("Needle")
    t.wait(lambda: t.has("tab-result-1"), "A click at the scrolled end lets Shift-Home select the entire query")
    t.click("tab-menu-clear")
    t.wait(lambda: t.has("tab-result-7"), "The long query clears")
    for button in ("right", "middle"):
        t.click(t.state()["size"][0] - 8, 180, button=button)
        t.wait(lambda: not t.has("tab-result-0"), f"Outside {button} press dismisses the list")
        show()
    t.ask("resize", width=800, height=360)
    t.wait(lambda: not t.has("tab-menu-search"), "Resizing dismisses the popup")
    t.settle()
    show()
    thumb = t.find("tab-menu-thumb")
    t.need(not t.has("tab-result-0"), "The list starts scrolled to the active tab")
    x, y = thumb.at()
    t.drag((x, y), (x, y - 210))
    t.wait(lambda: t.has("tab-result-0"), "Dragging the thumb reveals the top")
    t.shot("thumb-drag")
    t.keys("enter")
    t.wait(lambda: t.state()["tab"] != current, "The highlight followed the scrollbar")
