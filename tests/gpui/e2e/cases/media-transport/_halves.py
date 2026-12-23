"""A real page in two colours, and what the server says about sending it."""
import os
import re
import sys
import time
from pathlib import Path

for folder in ("agent-graph", "chromium"):
    sys.path.append(str(Path(__file__).parents[1] / folder))
from _graph import Graph
from _page import Browser, serve

from harness import address

# Set before the case's server starts: it then writes down every captured
# picture, every encoded one, and every one it sends as video.
os.environ["RUST_LOG"] = "graffitty_video"
PAGE = """<!doctype html><title>Halves</title><style>
body{margin:0;height:3000px}div{position:fixed;top:0;width:50%;height:100%}#a{background:#f020c0}#b{left:50%;background:#20e0e0}
input,button,b{position:fixed;left:30px;width:200px;height:36px;font:20px sans-serif}input{top:20px}button{top:70px}b{top:120px;color:white}
</style><div id=a></div><div id=b></div><input id=i><button onclick="this.clicks=(this.clicks||0)+1">Click</button><b id=n>0</b><script>
window.paint=(x,y)=>{a.style.background=x;b.style.background=y;return true};
let on=false;const step=()=>{n.textContent=+n.textContent+1;if(on)requestAnimationFrame(step)};
window.run=go=>{const start=go&&!on;on=go;if(start)step();return +n.textContent};
</script>"""


class Halves(Browser):
    @classmethod
    def open(cls, t, owner):
        browser = super().open(t, owner, serve(t, halves=PAGE) + "/halves.html")
        browser.owner, browser.graph = owner, Graph(t)
        return browser

    def resize(self, width, height):
        self.t.place(self.pane, 60, 100, width, height)
        self.t.settle()
        self.fits(f"{width} x {height}: the page takes the pane's shape")

    def eval(self, expression):
        """Run a script in the page, through the server."""
        ask = self.graph.ask(self.owner, "chromium.command", {"chromium": address(self.pane), "action": "cdp", "args": {
            "method": "Runtime.evaluate", "params": {"expression": expression, "awaitPromise": True, "returnByValue": True}}})
        reply = {}

        def answered():
            reply.update(self.graph.ask(self.owner, "chromium.result", {"chromium": address(self.pane), "ticket": ask["ticket"]}) or {})
            return "result" in reply
        self.t.wait(answered, "The page answers", 15, quiet=True)
        result = reply["result"]
        self.t.need("exceptionDetails" not in result, f"The page runs the script ({result})") if "exceptionDetails" in result else None
        return result["result"].get("value")

    def shows(self, left, right, label, by=20):
        """Both halves of the page have their colour in the window."""
        want, seen = [tuple(int(c[i:i + 2], 16) for i in (1, 3, 5)) for c in (left, right)], []

        def match():
            x, y, w, h = self.content()
            picture = self.t.capture(draw=True)
            size = self.t.state()["size"]
            seen[:] = [self.t.pixels(picture, (min(x + w * u, size[0] - 6), min(y + h * v, size[1] - 6), 4, 4)).getpixel((3, 3)) for u in (.4, .6) for v in (.5, .8)]
            return all(max(abs(a - b) for a, b in zip(pixel, want[i // 2])) < by for i, pixel in enumerate(seen))
        self.t.wait(match, f"{label}: the window shows the page's two colours", 10)
        self.t.shot(label.lower().replace(" ", "-"))

    def rounded(self, label):
        """The pane's bottom corners are cut off the page, as those of other panes."""
        x, y, w, h = self.content()
        picture = self.t.capture(draw=True)
        look = lambda left, up: self.t.pixels(picture, (left, y + h - up, 1, 1)).getpixel((0, 0))
        inside, corner = look(x + 20, 4), look(x + 1, 2)
        self.t.check(max(abs(a - b) for a, b in zip(inside, corner)) > 60, f"{label}: the pane's corners stay round {corner}")

    def paint(self, left, right, label, by=20):
        self.eval(f"paint('{left}','{right}')")
        self.shows(left, right, label, by)


class Trace:
    """The server's own log."""
    def __init__(self, t, pane):
        self.t, self.pane = t, pane

    def lines(self):
        return (self.t.server.directory / "server.log").read_text(errors="replace").splitlines()

    def count(self):
        """How many pictures were captured, encoded and sent as video."""
        lines = self.lines()
        return tuple(sum(bool(re.search(p, line)) for line in lines) for p in
                     (rf"Chromium {self.pane} capture revision", r" video \w+ revision \d+ packet epoch", rf"chromium {self.pane} sends epoch"))

    def codecs(self):
        return {m[1] for line in self.lines() if (m := re.search(r" video (\w+) revision \d+ packet", line))}

    def shared(self):
        """Whether the last word on this page is that nobody wants it as video."""
        told = [line for line in self.lines() if "no client wants a rendition" in line or re.search(rf"chromium {self.pane} sends epoch| video \w+ revision", line)]
        return bool(told) and "no client wants" in told[-1]
