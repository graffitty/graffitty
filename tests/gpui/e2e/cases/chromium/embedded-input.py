"""The mouse, the keyboard, the wheel and the trackpad inside a real page.
The test build draws the page's menu itself, where the app shows a native one:
a native menu would open on the user's screen."""
import time

from _page import INPUTS, Browser, serve

SETUP = {"client": '[effects]\nprofile = "off"\n'}  # A still camera.
SELECT_ALL = 50156  # Chromium's own command number.


def end_marker(t, browser):
    """The picture row where the page's orange end begins, or -1."""
    picture = t.capture(draw=True).convert("RGB")
    scale = picture.width / t.state()["size"][0]
    x, y, w, h = browser.content()
    for row in range(int(y * scale) + 2, int((y + h) * scale)):
        r, g, b = picture.getpixel((int((x + w * .6) * scale), row))
        if r > 128 and g < 115 and b < 77:
            return row
    return -1


def play(t):
    site, owner = serve(t, inputs=INPUTS), t.state()["pane"]
    t.gft("pane", "list")  # Learns the shell's access while the shell has the keyboard.
    t.say("Open a page in a floating Chromium pane")
    browser = Browser.open(t, owner, f"{site}/inputs.html")
    pane = browser.pane
    t.set_physics(False)
    t.set_tiling(False)
    t.place(owner, 930, 100, 320, 300)

    def size(width, height):
        t.place(pane, 60, 100, width, height)
        t.settle()
        browser.fits(f"The page takes the shape of a {width} by {height} pane")

    size(850, 650)
    host = browser.host()
    t.check(host["captureTransport"] == "iosurface" and host["captureFrames"] > 0, "The page arrives as shared GPU pictures")
    sample = t.pixels(t.capture(draw=True), (*browser.at(600, 300), 40, 40)).getpixel((20, 20))
    t.check(max(abs(a - b) for a, b in zip(sample, (24, 48, 68))) < 12, f"The pane shows the page's own colour {sample}")

    t.say("Click, type and select")
    t.click(browser.at(110, 50))
    browser.tells("A click presses the page's button once", clicks=1)
    t.click(browser.at(120, 115))
    browser.tells("A click puts the keyboard in the input", focus="i")
    t.type("hello chromium")
    browser.tells("The page's input gets the typed text", text="hello chromium")
    t.drag(browser.at(32, 170), browser.at(280, 170), seconds=.8)
    t.wait(lambda: len(browser.told()["picked"]) > 5 and browser.told()["picked"] in "Select these words in Chromium.", "Dragging selects the page's text")
    t.shot("selected")

    line = lambda: t.pixels(t.capture(draw=True), (*browser.at(300, 2), 200, 12)).tobytes()
    page = line()
    t.say("Hover over More for session details")
    t.move(t.find(f"{pane}-menu"))
    t.wait(lambda: line() != page, "Hover shows details over the page")
    t.shot("session-hover")
    t.move(browser.at(300, 160))
    t.wait(lambda: line() == page, "Moving away dismisses the information tooltip")
    t.say("Show the session information over the page")
    for shown in (True, False):
        t.click(f"{pane}-menu")
        t.wait(lambda: t.has("browser-toolbar-menu-9"), "The browser's menu opens", quiet=True)
        t.settle()
        t.click("browser-toolbar-menu-9")  # Session information, the last row.
        t.wait(lambda: t.has(f"browser-info-{pane}") == shown, "The line opens" if shown else "The line closes", quiet=True)
        t.settle()
        t.check((line() != page) == shown, "The line covers the top of the page" if shown else "The page is whole again")

    t.say("Right-click where the page refuses its menu, then on the input")
    t.click(browser.at(400, 280), button="right")
    browser.tells("The right click reaches the page", menus=1)
    until, opened = time.monotonic() + 1, False  # Chromium says nothing when there is no menu.
    while time.monotonic() < until:
        opened |= t.has("browser-context-menu-0")
    t.check(not opened, "No menu opens where the page prevents it")
    at = browser.at(120, 115)
    t.click(at, button="right")
    t.wait(lambda: t.has("browser-context-menu-0"), "Chromium's menu opens on the input")
    t.settle()
    t.shot("menu")
    menu = t.find("browser-context-menu-0").bounds
    # A menu taller than the room below the pointer moves up, as every app's does.
    t.check(abs(menu[0] - at[0]) <= 8 and menu[1] <= at[1] + 8 <= menu[1] + menu[3] + 8, "It opens at the clicked point")
    items = browser.host()["contextMenu"]["items"]
    usable = [item["id"] for item in items if item["enabled"] and item["type"] != 4]
    t.check(not browser.told()["all"] and SELECT_ALL in usable, "It offers Select All, and the text is not all selected yet")
    for _ in range(usable.index(SELECT_ALL) + 1):
        t.keys("down")
    t.shot("select-all")
    t.keys("enter")
    browser.tells("The arrow keys and Return run Select All in the page", all=True)
    t.check(not t.has("browser-context-menu-0"), "The menu closes")
    t.click(at, button="right")
    t.wait(lambda: t.has("browser-context-menu-0"), "The menu opens again")
    t.keys("escape")
    t.wait(lambda: not t.has("browser-context-menu-0"), "Escape closes it")
    t.check(browser.told()["text"] == "hello chromium", "The input keeps its text")

    t.say("Turn the mouse wheel")
    t.move(browser.at(400, 280))
    t.scroll(-3, lines=True)
    t.wait(lambda: browser.told()["y"] > 0, "The wheel scrolls the page")
    for _ in range(3):
        t.scroll(3, lines=True)
    browser.tells("It scrolls back to the top", y=0)

    t.say("Make the pane smaller and click again")
    size(650, 500)
    t.click(browser.at(110, 50))
    browser.tells("The click lands on the button in the smaller page", clicks=2)
    t.click(browser.at(110, 50))
    browser.tells("So does another", clicks=3)
    t.shot("smaller")

    t.say("Scroll past the end of the page")
    t.move(browser.at(400, 280))
    for _ in range(45):
        t.scroll(-3, lines=True)
    browser.tells("The wheel reaches the end", end=True)
    t.settle()
    bottom, rest = browser.told()["y"], end_marker(t, browser)
    strip = lambda: t.pixels(t.capture(draw=True), (*browser.at(80, 50), 20, browser.content()[3] - 60)).tobytes()
    still = strip()
    for _ in range(5):
        t.scroll(-3, lines=True)
        t.check(strip() == still, "One more wheel step leaves the picture still")

    x, y = t.at
    event = dict(type="scroll", x=x, y=y, mods=[])
    t.send(dict(event, dx=0, dy=0, phase="started"))
    pulled = []
    for i in range(24):
        # A real vertical swipe is never exactly vertical.
        t.send(dict(event, dx=.02 if i % 2 else -.02, dy=-10, phase="moved"))
        pulled.append(end_marker(t, browser))
        if i == 23:
            t.shot("stretched")
    t.send(dict(event, dx=0, dy=0, phase="ended"))
    back = []
    t.wait(lambda: back.append(end_marker(t, browser)) or back[-4:] == [back[-1]] * 4, "The page comes to rest after the swipe", quiet=True)
    t.check(rest > 0 and min(pulled + back) > 0, "The page's end stays in view all along")
    t.check(min(pulled) < rest - 3, f"A trackpad swipe stretches the page ({rest - min(pulled)} pixels)")
    snaps = sum(b > a + 2 for a, b in zip(pulled, pulled[1:]))
    t.check(snaps <= 1, f"It does not snap back while the fingers move ({snaps} times)")
    t.check(abs(back[-1] - rest) <= 1, f"It springs back to where it was ({back[-1] - rest} pixels off)")
    t.check(browser.told()["y"] == bottom, "The page is still scrolled to its end")

    host = browser.host()
    t.check(not host["nativeVisible"], "Chromium stays inside its pane")
    for count in ("visibleWindows", "unexpectedWindowOrders", "unexpectedKeyEvents", "unexpectedActivations", "errors"):
        t.check(host[count] == 0, f"Chromium counts no {count}")

    t.say("Click the page where it covers a terminal")
    # Last, so that a click which falls through spoils no other check.
    t.place(owner, 40, 80, 600, 400)
    t.click(t.find(f"pane-header-{pane}").at(.4))
    t.wait(lambda: t.state()["pane"] == pane, "The browser is in front")
    t.settle()
    for _ in range(12):
        t.move(browser.at(400, 280))
        t.scroll(30, lines=True)
    browser.tells("The page is at its top again", y=0)
    t.click(browser.at(110, 50))
    browser.tells("The page gets the click", clicks=4)
    t.settle()
    t.shot("covering")
    t.check(t.state()["pane"] == pane, "The terminal behind does not get it too: the browser stays in front with the keyboard")
