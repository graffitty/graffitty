"""Titles, addresses, tabs and pop-ups of a browser on the Mac, with the page's own
colours on the phone's screen.
Not covered: servers on Windows and Linux, and the choice of video codec."""
from _browser import Page, calm, near, serve
from _touch import released
from harness import address

BLUE, BROWN, GREEN = (20, 80, 160), (160, 80, 20), (20, 160, 80)
PAGE = "<!doctype html><title>{0}</title><body style='background:rgb{1};height:3000px' onclick=\"window.open('/popup.html')\">"


def play(t):
    owner = t.state()["pane"]
    site = serve(t, first=PAGE.format("First", BLUE), second=PAGE.format("Second", BROWN), popup=PAGE.format("Popup", GREEN))
    page = Page.open(t, owner, f"{site}/first.html")
    t.check(not t.has(f"{page.pane}-native"), "The phone offers no native window, which would open on the server")
    t.say("A new title and address")
    page.eval("document.title='First native page';location.hash='native-first';1")
    t.wait(lambda: page.page()["title"] == "First native page" and page.page()["url"].endswith("#native-first"), "Both reach the phone", 3)
    page.shows(BLUE, "The first page is on the screen")
    first = page.page()["id"]

    t.say("A second tab")
    t.tap(f"page-new-{page.pane}")
    t.wait(lambda: len(page.pages()) == 2 and page.page()["id"] != first, "It opens and is selected", 20)
    second = page.page()["id"]
    page.eval(f"location.href='{site}/second.html';1")
    page.shows(BROWN, "The second page is on the screen", seconds=20)
    t.shot("second")
    tab = lambda id: f"page-{page.pane}-{id}"
    calm(t)
    t.tap(t.find(tab(first)).at(.3))
    t.wait(lambda: page.page()["id"] == first, "A tap selects the first tab")
    page.shows(BLUE, "Its page is back")
    t.check(page.eval("document.title") == "First native page", "It is the same document")

    t.say("Move a tab, by the server")
    page.graph.ask(owner, "chromium.command", {"chromium": address(page.pane), "action": "tab-move", "args": {"chromium_id": second, "index": 0}})
    t.wait(lambda: [p["id"] for p in page.pages()] == [second, first], "The new order reaches the phone", 3)
    t.wait(lambda: t.find(tab(second)).bounds[0] < t.find(tab(first)).bounds[0], "The tabs are drawn in that order", 3)

    t.say("A tap that opens a pop-up")
    x, y, w, h = page.content()
    t.tap((x + w / 2, y + h / 2))
    t.wait(lambda: len(page.pages()) == 3 and page.page()["id"] not in (first, second), "The pop-up is a third tab", 20)
    popup = page.page()["id"]
    page.shows(GREEN, "It is on the screen")
    calm(t)
    t.shot("popup")

    t.say("Close the pop-up, then the first tab")
    for closing, left in ((popup, {first, second}), (first, {second})):
        page.graph.ask(owner, "chromium.command", {"chromium": address(page.pane), "action": "tab-close", "args": {"chromium_id": closing}})
        t.wait(lambda: {p["id"] for p in page.pages()} == left, f"{len(left)} left", 10)
    page.shows(BROWN, "The remaining page is on the screen")
    calm(t)
    t.tap(f"page-new-{page.pane}")
    t.wait(lambda: len(page.pages()) == 2, "New tabs still open", 20)
    page.close()
    released(t, owner)
