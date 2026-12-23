"""A browser pane on the phone. Chromium runs on the Mac, on the private server's
guarded copy; the phone gets its pictures as video. Import before the server starts."""
import os
import re
import sys
import time
from pathlib import Path

from _phone import calm, main_view, still  # Finds the other suites' helpers.
from harness import address

sys.path.append(str(Path(__file__).parents[1] / "media-transport"))
from _halves import Halves, Trace  # Makes the server write down its video.
from _page import serve
from phone import PACKAGE, shell


class Page(Halves):
    """`eval` runs a script in the page, through the server."""
    @classmethod
    def open(cls, t, owner, url, place=None):
        """Tap the browser button of the owner's title bar, and give it the whole main area,
        or a `place` of its own (x, y, width, height)."""
        t.settle = lambda seconds=40: still(t, seconds)  # The shared steps wait for the eye too.
        t.gft("pane", "list")  # Learns the shell's access while the shell has the keyboard.
        before = set(t.state()["metadata"])
        t.tap(f"pane-header-{owner}-chromium")
        t.wait(lambda: set(t.state()["metadata"]) - before, "A tap on the title bar opens a browser", 30)
        page = cls(t, int((set(t.state()["metadata"]) - before).pop()))
        from _graph import Graph
        page.owner, page.graph = owner, Graph(t)
        page.graph.env[owner] = t.pane_env  # So it does not type in the shell again.
        if place:
            t.place(page.pane, *place)  # A new floating pane can lie outside the view.
        page.ready()
        page.eval(f"location.href='{url}';1")
        t.wait(lambda: page.page()["url"].startswith(url) and not page.page()["loading"], "The test page opens", 30)
        if not place:
            page.fit()
        return page

    def eval(self, expression):
        """As in `Halves`, without a line in the report for each request."""
        def ask(method, **params):
            reply = self.graph.rpc(self.owner, method, {"chromium": address(self.pane), **params})
            if "error" in reply:
                self.t.need(False, f"{method} succeeds ({reply['error']})")
            return reply["result"]
        ticket = ask("chromium.command", action="cdp", args={"method": "Runtime.evaluate", "params": {
            "expression": expression, "awaitPromise": True, "returnByValue": True, "userGesture": True}})["ticket"]
        answer = self.t.wait(lambda: "result" in (r := ask("chromium.result", ticket=ticket) or {}) and r, "The page answers", 15, quiet=True)["result"]
        if "exceptionDetails" in answer:
            self.t.need(False, f"The page runs the script ({answer})")
        return answer["result"].get("value")

    def at(self, x, y):
        """As in `Browser`; a narrow, tall page is sent smaller than it is laid out."""
        left, top, width, _ = self.content()
        scale = width / self.eval("innerWidth")
        return left + x * scale, top + y * scale

    def fit(self, height=520):
        """Setup: a floating pane as wide as the main area, clear of the floating buttons."""
        t = self.t
        t.set_physics(False)
        t.set_tiling(False)
        calm(t)
        main_view(t)
        x, y, w, h = t.state()["area"]
        t.place(self.pane, x + 4, y + 4, w - 8, height)
        t.place(self.owner, x + 4, y + height + 12, w - 8, h - height - 16)
        t.tap(t.find(f"pane-header-{self.pane}").at(.2))
        t.wait(lambda: t.state()["pane"] == self.pane, "A tap focuses the browser", quiet=True)
        calm(t)
        main_view(t)
        self.fits("The page fills its pane")

    def color(self, u=.5, v=.5):
        """The page's colour on the phone's screen, at a part of its width and height."""
        x, y, w, h = self.content()
        return self.t.pixels(self.t.capture(), (x + w * u, y + h * v, 4, 4)).getpixel((3, 3))[:3]

    def shows(self, wanted, message, u=.5, v=.5, seconds=15):
        seen = []
        def match():
            seen[:] = [self.color(u, v)]
            return near(seen[0], wanted)
        self.t.wait(match, message, seconds, quiet=True)
        self.t.check(True, f"{message} (sent {wanted}, seen {seen[0]})")

    def codecs(self):
        """The video the server has sent so far, from its own log."""
        return Trace(self.t, self.pane).codecs()

    def close(self):
        t, pid = self.t, self.t.pid(self.owner)
        t.tap(f"pane-header-{self.pane}-close")
        t.wait(lambda: t.state()["closing"] or str(self.pane) not in t.state()["metadata"], "The close button acts", quiet=True)
        if t.state()["closing"]:
            t.keys("enter")
        t.wait(lambda: str(self.pane) not in t.state()["metadata"], "The browser closes", 20)
        t.check(t.pid(self.owner) == pid, "The first terminal lives on")


def terminal(t, pane):
    """Tap into a terminal. Its title can be under the resize edge of a floating
    neighbour, which reaches 36 points out for fingers."""
    t.tap(t.find(f"terminal-surface-{pane}").at(.3, .4))
    t.wait(lambda: t.state()["pane"] == pane, "The terminal has the keyboard", quiet=True)


def near(a, b, by=30):
    """Video changes colours a little."""
    return max(abs(p - q) for p, q in zip(a, b)) < by


def decoders():
    """The video decoders that Android has given to the app."""
    text = shell("dumpsys", "media.resource_manager", check=False)
    return re.findall(r"Name: (\S*decoder\S*)", text)


def moving(t, pages, seconds):
    """Watch the phone's display: the new pictures of each page, its longest pause, and
    how many pictures the display recording had at all."""
    from phone import VIEW
    scale = VIEW / max(t.fingers.width, t.fingers.height)
    boxes = []
    for page in pages:
        x, y, w, h = page.content()
        (left, top), (right, bottom) = t.on_display(x + w * .3, y + h * .3), t.on_display(x + w * .7, y + h * .5)
        boxes.append([round(n * scale) for n in (left, top, right, bottom)])
    last, new, pause, since = [None] * len(pages), [0] * len(pages), [0.] * len(pages), [time.monotonic()] * len(pages)
    picture, shown, start = None, 0, time.monotonic()
    while (now := time.monotonic()) - start < seconds:
        if t.screen.latest is not picture:
            picture, shown = t.screen.latest, shown + 1
            for i, box in enumerate(boxes):
                look = picture.crop(box).resize((8, 8)).tobytes()
                if last[i] is None or max(abs(a - b) for a, b in zip(look, last[i])) > 6:
                    pause[i], since[i] = max(pause[i], now - since[i]), now
                    last[i], new[i] = look, new[i] + 1
        time.sleep(.004)
    return new, [max(p, time.monotonic() - s) for p, s in zip(pause, since)], shown
