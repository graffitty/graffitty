"""A phone uses a browser that runs on another computer. The page's pictures come
over the network; what it gets is read from the page's own title, on the phone.
Not visible to a test: which video codec carries the pictures, and at what size."""
import sys
from pathlib import Path

from _touch import Finger, calm, double_tap, main_view, phone, remote_server, zoom

sys.path.append(str(Path(__file__).parents[1] / "chromium"))
from _page import INPUTS, Browser, serve

SETUP = {"server_config": remote_server()}
PLAIN = "<!doctype html><title>{0}</title><body style='background:rgb{1}'>"
BLUE, RED = (20, 80, 160), (150, 50, 40)


def play(t):
    site = serve(t, inputs=INPUTS, first=PLAIN.format("First", BLUE), second=PLAIN.format("Second", RED))
    owner = t.state()["pane"]
    with phone(t) as p:
        use(t, p, site, owner)


def use(t, p, site, owner):
    t.say("Open a browser from the phone; it runs on the server's computer")
    before = set(p.state()["metadata"])
    p.tap(f"pane-header-{owner}-chromium")
    p.wait(lambda: set(p.state()["metadata"]) - before, "The phone gets the new browser pane", 20)
    pane = int((set(p.state()["metadata"]) - before).pop())
    browser = Browser(p, pane)
    browser.ready()
    main_view(p)
    calm(p)
    t.check(str(pane) in t.state()["metadata"], "The computer has the same browser")
    t.check(not p.has(f"{pane}-native"), "The phone offers no native window, which would open on the server")

    def color():
        x, y, w, h = browser.content()
        return p.pixels(p.capture(draw=True), (x + w / 2, y + h / 2, 8, 8)).getpixel((4, 4))

    def shows(wanted, message):
        p.wait(lambda: max(abs(a - b) for a, b in zip(color(), wanted)) < 20, message, 15)
        t.check(True, f"Its colour is {color()}, sent as {wanted}")

    def go(address):
        """Tap the address bar and type. A Mac's address bar selects all with ⌘A."""
        p.tap(p.find(f"url-{pane}"))
        p.wait(lambda: p.state()["pane"] == pane, "The tapped address bar has the keyboard", quiet=True)
        p.keys("cmd+a")
        p.type(address, enter=True)
        p.wait(lambda: browser.page()["url"] == address and not browser.page()["loading"], "Enter opens the typed address", 20)
        p.settle()

    t.say("Type addresses")
    go(f"{site}/first.html")
    shows(BLUE, "The page's pictures reach the phone")
    p.shot("first-page")
    go("about:blank")
    shows((255, 255, 255), "The phone shows the blank page")

    t.say("Type in the page")
    go(f"{site}/inputs.html#one")
    def write(label, text):
        clicks = browser.told()["clicks"]
        p.tap(browser.at(110, 50))  # Far from the next tap: two close ones are a double tap.
        browser.tells(f"{label}: a tap presses the page's button once", clicks=clicks + 1, focus="b")
        p.tap(browser.at(280, 115))
        browser.tells(f"{label}: a tap puts the keyboard in the page's input", focus="i")
        p.type("한A")
        browser.tells(f"{label}: Korean and Latin letters arrive", text=text)
    write("Full size", "한A")

    t.say("Go back and forward")
    go(f"{site}/inputs.html#two")
    for button, part in (("back", "#one"), ("forward", "#two")):
        p.tap(f"{pane}-{button}")
        p.wait(lambda: browser.page()["url"].endswith(part), f"{button.capitalize()} goes to {part}")

    t.say("Zoom out, so that the page is small, and type again")
    zoom(p, .5)
    t.check(p.state()["view"]["scale"] < .6, "The pane is half as large")
    write("Half size", "한A한A")
    p.shot("half-size")
    main_view(p)
    calm(p)
    write("Full size again", "한A한A한A")

    t.say("Show the browser's processor and memory use")
    p.action("PaneStatus")
    p.settle(30)
    double_tap(p, "dock-sidebar-edge-0")  # Widens the folded panels, which show less.
    p.settle(30)

    def cells():
        panels = p.state()["hits"]["panels"].values()
        return {key for panel in panels if panel["name"] == "pane-status" for key, _ in panel["hits"]}
    # The cells exist only once values are measured (resources.rs).
    p.wait(lambda: {"metric-cpu", "metric-memory", "metric-processes"} <= cells(), "The pane status panel shows measured values", 20)
    p.settle(30)
    p.shot("pane-status")
    double_tap(p, "dock-sidebar-edge-0")
    p.action("PaneStatus")
    main_view(p)
    calm(p)
    browser.fits("The page fills its pane again")

    t.say("Drag a page's tab past another")
    go(f"{site}/first.html")
    p.tap(f"page-new-{pane}")
    p.wait(lambda: len(browser.pages()) == 2, "A second page opens", 20)
    p.settle()
    go(f"{site}/second.html")
    shows(RED, "The phone shows the second page")
    ids = [page["id"] for page in browser.pages()]
    left = lambda page: p.find(f"page-{pane}-{page}").bounds[0]
    t.check([page["title"] for page in browser.pages()] == ["First", "Second"] and left(ids[0]) < left(ids[1]), "First is before Second")
    start, past = (p.find(f"page-{pane}-{page}").at(.4) for page in ids)
    finger = Finger(p, start)
    finger.to((past[0] + (past[0] - start[0]) * .6, start[1]), .4)
    p.shot("dragged-tab")
    finger.lift()
    returned = []
    def confirmed():
        returned.append(left(ids[0]) < left(ids[1]))
        return [page["id"] for page in browser.pages()] == ids[::-1]
    p.wait(confirmed, "The server confirms the new order", 3)
    p.settle()
    t.check(not any(returned) and left(ids[1]) < left(ids[0]), "The dropped tab stays where it was dropped, all along")
    shows(BLUE, "The dragged page is the one shown")
    p.shot("dropped-tab")

    t.say("Close the browser")
    pid = p.pid(owner)
    p.tap(f"pane-header-{pane}-close")
    p.wait(lambda: p.state()["closing"] or str(pane) not in p.state()["metadata"], "The close button acts", quiet=True)
    if p.state()["closing"]:
        p.keys("enter")
    p.wait(lambda: str(pane) not in p.state()["metadata"], "Only the browser closes")
    t.check(p.tab_panes() == [owner] and p.pid(owner) == pid, "Its terminal lives on")
