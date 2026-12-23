"""The menu of a link in the terminal: open it, show it in Chromium, copy it.
It closes with its pane."""
import os
import signal
import sys
from pathlib import Path

sys.path.append(str(Path(__file__).parents[1] / "integration"))
sys.path.append(str(Path(__file__).parents[1] / "chromium"))
from _page import serve  # noqa: E402
from _tty import Tty, clipboard  # noqa: E402

SETUP = {"client": '[effects]\nprofile = "off"\n'}


def play(t):
    tty, tab = Tty(t), t.state()["tab"]
    link = f"{serve(t, page='<title>Linked page</title>')}/page.html"
    tty.write(f"\x1b[2J\x1b[3;1H{link}\x1b[5;1Hplain words\x1b[8;1H", "plain words")
    t.settle()
    rows = lambda: [e for e in t.elements() if e.name.startswith("link-menu-")]

    def open_menu():
        t.click(tty.cell(5.5, 2.5), button="right")
        t.wait(lambda: len(rows()) == 3, "The menu has its three rows", quiet=True)

    t.say("Right-click words, then the link")
    t.click(tty.cell(3.5, 4.5), button="right")
    t.settle()
    t.check(not rows(), "Plain words have no link menu")
    open_menu()
    t.check(rows()[0].bounds[1] < rows()[1].bounds[1] < rows()[2].bounds[1], "The link has one, with three rows")
    t.shot("menu")
    t.keys("escape")
    t.wait(lambda: not rows(), "Escape closes it")

    t.say("Copy, then open")
    t.ask("clipboard", text="old")
    open_menu()
    t.click(rows()[2])
    t.soon(lambda: clipboard(t) == link, "Copy Link Address copies the whole address")
    opened = lambda: [entry for entry in t.link.ask("guard")["blocked"] if entry.startswith("open ")]
    t.check(not opened() and len(t.tab_panes()) == 1, "It opens nothing")
    open_menu()
    t.click(rows()[0])
    t.soon(opened, "Open in Browser asks the Mac to open a link")
    t.check(opened() in ([], [f"open {link}"]), "Once, with this address")

    t.say("Show it in a Chromium pane")
    open_menu()
    t.click(rows()[1])
    pages = lambda: [p for d in t.state()["metadata"].values() for p in (d.get("state") or {}).get("tabs") or []]
    t.wait(lambda: any(p["title"] == "Linked page" for p in pages()), "A Chromium pane shows the page", 30)
    t.settle()
    t.check(len(pages()) == 1 and t.state()["tab"] == tab and len(t.tab_panes()) == 2, "One page, beside the terminal")
    t.shot("chromium")

    t.say("A program that tracks the mouse gets the right click")
    before = len(tty.received)
    t.click(t.find(f"pane-header-{tty.pane}").at(.3))
    t.wait(lambda: t.state()["pane"] == tty.pane, "The terminal has the keyboard", quiet=True)
    tty.write("\x1b[?1000h\x1b[?1006h")
    t.click(tty.cell(3.5, 4.5), button="right")
    tty.got("\x1b[<2;4;5M\x1b[<2;4;5m", "The press and the release, at the cell", since=before)
    t.check(not rows(), "No menu opens")
    tty.write("\x1b[?1000l\x1b[?1006l")

    t.say("Close the pane under its open menu")
    under = t.split(tty.pane, "split_down")
    other = Tty(t, name="other")
    t.need(other.pane == under, "The program runs in the new pane")
    other.write(f"\x1b[2J\x1b[3;1H{link}\x1b[8;1H", link[:20])
    t.ask("clipboard", text="old")
    before = len(opened())
    t.click(other.cell(5.5, 2.5), button="right")
    t.wait(lambda: len(rows()) == 3, "The link's menu opens")
    spot = rows()[2].at()
    t.shot("menu-over-closing-pane")
    os.kill(other.pid, signal.SIGKILL)  # The menu covers the pane's own close button.
    t.wait(lambda: str(under) not in t.state()["metadata"], "The pane closes")
    t.wait(lambda: not rows(), "Its menu closes with it")
    t.settle()
    t.click(spot)
    t.settle()
    t.check(clipboard(t) == "old" and len(opened()) == before and len(pages()) == 1, "A click where its rows were does nothing")
    t.click(t.find(f"pane-header-{tty.pane}").at(.3))
    since = len(tty.received)
    t.type("k")
    tty.got("k", "The keyboard works in the other terminal", since=since)

    tty.finish()
