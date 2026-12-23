"""On this Mac a page reaches the app as shared GPU pictures. The server's own
trace tells: it encodes no video, while the page's new colours are painted.
At each connection it sends a few video pictures until the app has proved that
it can share them (`Channels::deliver` in apps/server/src/chromium_gpu.rs)."""
import os

from _halves import Halves, Trace, address

SETUP = {"client": '[effects]\nprofile = "off"\n'}
START = ("#f020c0", "#20e0e0")


def play(t):
    owner = t.state()["pane"]
    t.gft("pane", "list")  # Learns the shell's access while the shell has the keyboard.
    pid = t.pid(owner)
    t.say("Open a page of two colours")
    page = Halves.open(t, owner)
    trace, chromium = Trace(t, page.pane), page.host()["pid"]
    page.shows(*START, "Initial")

    def shared(label, act):
        """`act` brings new pictures, and none of them as video."""
        t.wait(trace.shared, f"{label}: the app shares the GPU's pictures")
        before = trace.count()
        act()
        after = trace.count()
        t.check(after[0] > before[0], f"{label}: the page draws new pictures ({after[0] - before[0]})")
        t.check(after[1:] == before[1:], f"{label}: none is encoded or sent as video {after[1:]} {before[1:]}")

    def frame(label):
        """The shared picture has every pixel of the page."""
        def whole():
            host = page.host()
            return host["frameSize"] == [n * host["backingScale"] for n in host["previewSize"]]
        t.wait(whole, f"{label}: the picture has the page's size in pixels")
        t.check(page.eval("[innerWidth,innerHeight]") == page.host()["previewSize"], f"{label}: the page is laid out for it")

    shared("New colours", lambda: page.paint("#f0d020", "#2050e0", "Changed"))

    def use():
        t.click(page.at(130, 88))
        t.wait(lambda: page.eval("document.querySelector('button').clicks") == 1, "A click presses the page's button")
        t.click(page.at(130, 38))
        t.type("héllo 한글 ✓")
        t.wait(lambda: page.eval("i.value") == "héllo 한글 ✓", "The page gets the typed Unicode")
        t.move(page.at(600, 300))
        t.scroll(-200)
        t.wait(lambda: page.eval("scrollY") > 50, "The page scrolls")
    t.say("Click, type and scroll")
    shared("In use", use)

    t.say("Resize the pane while the page runs")
    t.set_physics(False)
    t.set_tiling(False)
    t.place(owner, 930, 100, 320, 300)

    def resize():
        page.eval("run(true)")
        for number, (width, height) in enumerate(((2060, 560), (802, 602), (640, 420), (860, 640))):
            colors = (("#20e0e0", "#f020c0"), ("#f0d020", "#2050e0"))[number % 2]
            page.resize(width, height)
            frame(f"{width} x {height}")
            before = page.eval("+n.textContent")
            t.wait(lambda: page.eval("+n.textContent") > before + 5, "It still runs", quiet=True)
            # A page wider than the window is judged by its left half and what shows of the right.
            page.paint(*colors, f"{width} wide")
            page.rounded(f"{width} wide")
        page.eval("run(false)")
    shared("Resized", resize)

    t.say("Hide the page, change it, and show it again")
    t.click(t.find(f"pane-header-{owner}").at(.3))
    tab = t.state()["tab"]

    def hide():
        t.action("NewTab")
        t.wait(lambda: t.state()["tab"] != tab, "Another tab opens")
        t.settle()
        page.eval("paint('#9030e0','#20d0b0')")
        t.select_tab(t.order().index(tab))
        page.shows("#9030e0", "#20d0b0", "Shown again")
    shared("Hidden and shown", hide)

    t.say("Start a new app: it shares the same page")
    t.click(t.find(f"pane-header-{owner}").at(.3))
    t.settle()
    t.relaunch(video=True)
    page.ready()
    t.check(page.host()["pid"] == chromium and t.pid(owner) == pid, "Chromium and the shell are the same")
    t.check(page.eval("i.value") == "héllo 한글 ✓", "The page keeps its text")
    page.shows("#9030e0", "#20d0b0", "Reconnected")
    shared("After the restart", lambda: page.paint("#f0d020", "#2050e0", "Reconnected and changed"))

    t.say("Close the page")
    page.graph.ask(owner, "chromium.close", {"chromium": address(page.pane)})
    t.wait(lambda: str(page.pane) not in t.state()["metadata"], "Its pane closes")
    t.wait(lambda: not running(chromium), "Its Chromium ends")
    t.check(t.pid(owner) == pid and running(pid), "The shell runs on")


def running(pid):
    try:
        os.kill(pid, 0)
        return True
    except ProcessLookupError:
        return False
