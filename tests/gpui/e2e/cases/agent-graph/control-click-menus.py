"""Control-click reaches the same menus as a right click while editing wires."""
import sys
from pathlib import Path

from _graph import Graph

sys.path.extend(str(Path(__file__).parents[1] / suite) for suite in ("integration", "sessions", "chromium"))
from _apps import new_session  # noqa: E402
from _page import Browser, INPUTS, serve  # noqa: E402
from _tty import Tty, held  # noqa: E402

SETUP = {"macos_control_click": True, "client": '[effects]\nprofile = "off"\n[world]\npath = "flat-2d"\n'}


def play(t):
    graph, owner = Graph(t), t.state()["pane"]
    new_session(t, "other")
    graph.node(owner)
    t.action("Overview")
    t.settle()
    t.need(t.has("graph-diagram"), "The graph accepts wire gestures")

    def menu(target, label, visible):
        t.mods = ["ctrl"]
        t.move(target)
        t.press()
        t.mods = []
        t.release()
        t.wait(visible, f"Control-click opens the {label} menu")
        t.settle()
        t.shot(label)
        t.keys("escape")
        t.wait(lambda: not visible(), "Escape closes it")
        t.settle()

    t.wait(lambda: any(s["name"] == "other" for s in t.state()["sessions"]), "The other session is listed")
    other = next(s["id"] for s in t.state()["sessions"] if s["name"] == "other")
    panel = next(name for name, p in t.state()["hits"]["panels"].items() if p["name"] == "sessions")
    menu(t.button(panel, f"session-shared://local-{other}"), "session",
         lambda: any(e.shown and "context-menu-" in e.name for e in t.elements()))

    tty = Tty(t, owner)
    tty.write("\x1b[2J\x1b[14;1Hhttps://example.org/graph\x1b[8;1H", "example.org")
    t.action("Overview")
    t.settle()
    t.need(t.has("graph-diagram"), "The graph is still editable over the terminal")
    menu(tty.cell(5.5, 13.5), "link", lambda: t.has("link-menu-0"))
    opened = lambda: [entry for entry in t.link.ask("guard")["blocked"] if entry.startswith("open ")]
    t.check(not opened(), "Control-click does not activate the link")
    with held(t, "cmd"):
        t.click(tty.cell(5.5, 13.5))
    t.wait(lambda: opened() == ["open https://example.org/graph"], "Command-click opens the link exactly once")

    tty.write("\x1b[?1000h\x1b[?1006h")
    since = len(tty.received)
    with held(t, "ctrl"):
        t.click(tty.cell(8.5, 16.5))
    tty.got("\x1b[<2;9;17M\x1b[<2;9;17m", "Control-click reports one plain right press and release", since)
    tty.write("\x1b[?1000l\x1b[?1006l")
    tty.finish()

    # Keep the input large enough to hit in a narrow pane at Overview scale.
    page = INPUTS + "<style>input{top:25vh;left:10vw;width:80vw;height:50vh;z-index:1}</style>"
    browser = Browser.open(t, owner, serve(t, inputs=page) + "/inputs.html")
    t.action("Overview")
    t.settle()
    t.need(t.has("graph-diagram"), "The graph is still editable over the page")
    width, height = browser.size()
    menu(browser.at(width / 2, height / 2), "browser", lambda: t.has("browser-context-menu-0"))
    browser.tells("The page got exactly one context click", menus=1)
