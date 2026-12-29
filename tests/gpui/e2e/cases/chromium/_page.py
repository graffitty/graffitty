"""Real pages in a Chromium pane. Each page writes what happened to it in its
title, which the app shows and reports: no script is run in the page."""
import functools
import json
import sys
import threading
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

sys.path.append(str(Path(__file__).parents[1] / "agent-graph"))
from _graph import Graph

from harness import WINDOWS, number

# A button, an input and a line of text above a tall page with an orange end.
INPUTS = """<!doctype html><title>-</title><style>
body{margin:0;background:#183044;color:white;font:24px sans-serif;height:3000px}
button,input,p{position:absolute;left:30px;margin:0}
button{top:30px;width:200px;height:45px}input{top:95px;width:260px;height:40px}
p{top:155px;white-space:nowrap}
div{position:absolute;top:2900px;height:100px;width:100%;background:#c85020}
</style><button id=b>Click me</button><input id=i><p id=p>Select these words in Chromium.</p><div></div>
<script>
let clicks=0,menus=0;
const tell=()=>document.title=JSON.stringify({clicks,menus,text:i.value,focus:document.activeElement.id,
 all:i.value.length>0&&i.selectionEnd-i.selectionStart===i.value.length,picked:String(getSelection()),
 y:scrollY,end:Math.abs(scrollY+innerHeight-document.documentElement.scrollHeight)<=1});
b.onclick=()=>{clicks++;tell()};
addEventListener('contextmenu',e=>{menus++;if(e.target!==i)e.preventDefault();tell()});
for(const n of['input','scroll','resize','load','focusin','focusout','selectionchange'])addEventListener(n,tell,true);
</script>"""


class Quiet(SimpleHTTPRequestHandler):
    def log_message(self, *_):
        pass


def serve(t, **pages):
    """Serve pages from the case's private folder, on this Mac only; returns their address."""
    folder = t.home / "web"
    folder.mkdir(exist_ok=True)
    for name, html in pages.items():
        (folder / f"{name}.html").write_text(html)
    server = ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Quiet, directory=str(folder)))
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return f"http://127.0.0.1:{server.server_port}"


class Browser:
    """A Chromium pane, seen through the app `t`."""
    def __init__(self, t, pane):
        self.t, self.pane = t, pane

    @classmethod
    def open(cls, t, owner, url):
        """Open a page as the owner's shell would."""
        pane = number(Graph(t).ask(owner, "chromium.create", {"url": url})["pane"])
        browser = cls(t, pane)
        browser.ready()
        return browser

    def ready(self):
        self.t.wait(lambda: str(self.pane) in self.t.state()["metadata"] and self.t.has(f"url-{self.pane}")
                    and self.pages() and not self.page()["loading"] and self.captured(), "Chromium shows its page", 30)
        self.t.settle()

    def host(self):
        return self.t.state()["metadata"][str(self.pane)]["state"]

    def captured(self):
        """Whether a picture of the page left Chromium; on Windows, whether the app has it."""
        return str(self.pane) in self.t.state()["imported"] if WINDOWS else self.host()["captureFrames"] > 0

    def pages(self):
        return self.host().get("tabs") or []

    def page(self):
        return next(p for p in self.pages() if p["selected"])

    def told(self):
        """What the page last wrote in its title."""
        title = self.page()["title"]
        return json.loads(title) if title.startswith("{") else {}

    def tells(self, message, seconds=5, **expected):
        """Wait until the page tells every expected value."""
        self.t.wait(lambda: {k: self.told().get(k) for k in expected} == expected, message, seconds)

    def size(self):
        """The size of the picture that the app draws, in the page's points."""
        if not WINDOWS:
            return self.host()["previewSize"]
        # The shared picture has the size that the pane has on screen.
        return [round(side / (self.host().get("renderScale") or 1)) for side in self.t.state()["imported"][str(self.pane)][1:]]

    def content(self):
        """Where the page is drawn: left, top, width, height. It fills the
        pane's width and ends at its bottom, below the address bar."""
        x, y, w, h = self.t.box(self.pane)
        width, height = self.size()
        return x, y + h - w * height / width, w, w * height / width

    def fits(self, message):
        """The page's shape is the room below the address bar. A narrow pane
        shows a page 1280 points wide, drawn smaller (browser.rs `page_size`)."""
        bar = self.t.find(f"url-{self.pane}").bounds
        self.t.wait(lambda: 0 <= self.content()[1] - bar[1] - bar[3] < 12, message)
        self.t.settle()

    def at(self, x, y):
        """The window point of a point of the page."""
        left, top, width, _ = self.content()
        scale = width / self.size()[0]
        return left + x * scale, top + y * scale

    def go(self, url):
        """Type an address in the address bar."""
        t = self.t
        t.click(t.find(f"url-{self.pane}"))
        t.keys("ctrl+a" if WINDOWS else "cmd+a")
        t.type(url, enter=True)
        t.wait(lambda: self.page()["url"].startswith(url) and not self.page()["loading"], "The typed address opens", 20)
