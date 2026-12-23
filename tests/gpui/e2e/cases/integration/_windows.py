"""Several workspace windows in one case."""
import runpy
import sys
from pathlib import Path

CASES = Path(__file__).parents[1]
sys.path.append(str(CASES / "sessions"))
Base = runpy.run_path(str(CASES / "tabs-and-panes/single-tab-window-drag.py"))["Desk"]


class Desk(Base):
    def use(self, window):
        self.t.window = window
        self.t.ask("activate")
        return self.t.settle()

    def new(self):
        """Open a window from the one in use, and use it."""
        t, known = self.t, set(self.windows())
        t.action("NewWindow")
        t.wait(lambda: set(self.windows()) - known, "Another window opens")
        window = (set(self.windows()) - known).pop()
        t.window = window
        t.wait(lambda: t.state()["ready"], "It has a terminal", 20, quiet=True)
        self.use(window)
        return window

    def shot(self, name):
        """The picture of the window in use alone, whatever lies over it."""
        t = self.t
        t.capture(draw=True).convert("RGB").save(t.folder / f"{name}.png")
        t.shots.append(f"{name}.png")

    def say(self, word, color, pane=None):
        """Clear the focused terminal and print a coloured word in it."""
        t = self.t
        t.run(f"printf '\\033[2J\\033[H\\033[{color}m%s\\033[0m\\n' {word}_$((40+2))", pane, f"{word}_42")
        t.settle()

    def join(self, window, into, closes=True):
        """Drop a window's only tab at the end of another window's tab bar."""
        t = self.t
        before = len(self.state(into)["layout"]["order"])
        self.use(into)  # Then no other window lies over its bar.
        last = self.on_screen(into, t.find(f"tab-slot-{t.order()[-1]}").at(.95))
        self.lift(window)
        self.to(last[0], last[1] + 150, .8)
        self.to(*last)
        t.window = into
        self.shot(f"join-{window & 0xffffffff}")
        t.window = window
        t.release()
        if closes:
            t.wait(lambda: window not in self.windows(), "The emptied window closes", 15)
        t.wait(lambda: len(self.state(into)["layout"]["order"]) == before + 1, "The other window has the tab", 15)
        self.use(into)

    def tear(self, window, tab):
        """Drag one of several tabs out below its bar; returns its new window."""
        t, known = self.t, set(self.windows())
        self.use(window)
        t.move(t.find(f"tab-{tab}").at(.3))
        t.press()
        self.point = x, y = self.on_screen(window, t.at)
        self.to(x + 40, y + 420, 1.2, follows=False)
        t.release()
        t.wait(lambda: set(self.windows()) - known, "It has a window of its own", 15)
        new = (set(self.windows()) - known).pop()
        t.wait(lambda: self.state(new)["ready"] and tab in self.state(new)["layout"]["order"], "The tab is in it", 15)
        self.use(new)
        return new

    def text(self, window, pane):
        return self.t.link.ask("text", window=window, pane=pane, scrollback=False)["text"]

    def view(self, window):
        """What must not change in a window that is not in use."""
        now = self.state(window)
        fonts = {pane: data.get("font_size") for pane, data in now["metadata"].items()}
        return now["tab"], now["pane"], now["view"], now["rects"], fonts

    def connect(self, url, token):
        """Sign the window in use in to a server, in the Servers window."""
        t, window = self.t, self.t.window
        known = {w["id"] for w in t.windows()}
        t.menu("Servers…")
        t.wait(lambda: {w["id"] for w in t.windows()} - known, "Servers opens", quiet=True)
        t.window = ({w["id"] for w in t.windows()} - known).pop()
        t.click(t.wait(lambda: t.has("add-server") and t.find("add-server"), "It lists the servers", quiet=True))
        t.wait(lambda: t.has("server-field-3"), "It asks for the address", quiet=True)
        for index, text in ((2, url), (3, token)):
            t.click(f"server-field-{index}")
            t.keys("cmd+a")
            t.type(text)
        self.shot("servers")
        old = self.state(window)["workspace"], self.state(window)["pane"], self.state(window)["metadata"]
        t.click("server-save")
        t.window = window
        def swapped():
            now = self.state(window)
            return now["ready"] and now["metadata"] != old[2] and all(
                now["metadata"].get(p, {}).get("pid") != old[2][p]["pid"] for p in old[2])
        t.wait(swapped, "The window shows the server's terminal", 30)
        self.use(window)
