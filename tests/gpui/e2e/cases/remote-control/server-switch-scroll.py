"""Switch servers at the bottom of a long Sessions list."""
import runpy
from pathlib import Path

stay = runpy.run_path(str(Path(__file__).with_name("servers-stay-connected.py")))
Computer, add, choose, shell, LOCAL, sessions, arrives, listed = (
    stay[k] for k in ("Computer", "add", "choose", "shell", "LOCAL", "sessions", "arrives", "listed")
)


SETUP = {"client": '[effects]\nprofile = "world"\n'}


def play(t):
    bravo = Computer(t, "Bravo")
    try:
        here = shell(t)
        for i in range(30):
            t.gft("session", "new", "-d", "-s", f"work-{i}")
        t.wait(lambda: len(listed(t, LOCAL)["sessions"]) == 31 and listed(t, LOCAL)["system_usage"],
               "The local list fills the panel")
        t.click("dock-sidebar-edge-0", clicks=2)
        t.settle()
        panel = sessions(t)
        t.move(t.find(panel))
        t.scroll(-360)
        t.settle()
        prefix = f"session-{LOCAL}-"
        key = next(key for key, box in t.state()["hits"]["panels"][panel]["hits"]
                   if key.startswith(prefix) and "/" not in key[len(prefix):] and 80 < box[1] < 180)
        local = key[len(prefix):]
        t.need(local != "$1", "A later local session is in view")
        anchor = t.button(panel, key).bounds[1]
        t.set_world("flat-2d")
        with t.hold_load("first-remote-tab"):
            add(t, bravo, 0)
            t.wait(lambda: t.state()["server"] == bravo.url and t.has(panel), "Bravo opens before its tab arrives")
            t.set_world("flat-3d")
            state = t.state()
            t.need(not state["ready"] and state["view"] is None and state["tab"] is None,
                   "Bravo has no painted tab")
            t.check(abs(t.button(panel, key).bounds[1] - anchor) < 1, "The connecting server keeps the scroll position")
            t.shot("connecting")
            choose(t, LOCAL, local)
            t.wait(lambda: t.state()["workspace"] == local and t.state()["ready"], "Home returns before Bravo's first tab")
            t.settle()
            t.check(t.state()["world"] == "flat-3d", "The world chosen without a tab survives")
            t.check(abs(t.button(panel, key).bounds[1] - anchor) < 1, "Home keeps the scrolled row")
        t.wait(lambda: listed(t, bravo.url)["sessions"] and listed(t, bravo.url)["system_usage"],
               "Bravo finishes connecting in the background", 20)
        # Leave Home with compact bounds so returning to it exercises the
        # first expanded frame after the other server widens the panel.
        t.click("dock-sidebar-edge-0", clicks=2)
        t.settle()
        t.move(t.find(panel))
        t.scroll(-100, lines=True)
        t.settle()
        choose(t, bravo.url)
        t.wait(lambda: "session" in t.state()["moving"], "The next switch plays a transition")
        t.wait(lambda: t.state()["server"] == bravo.url and t.state()["ready"], "Bravo has a terminal")
        there = shell(t)
        t.check(there != here and t.state()["world"] == "flat-3d", "Bravo opens in the same world")
        t.settle()
        t.click("dock-sidebar-edge-0", clicks=2)
        t.settle()
        t.move(t.find(panel))
        t.scroll(-100, lines=True)
        t.settle()
        header = f"server-{bravo.url}"
        row = f"session-{bravo.url}-$1"

        def top():
            return t.button(panel, header).bounds[1]

        t.click(t.button(panel, header))
        t.settle()
        before = top()
        t.shot("folded")
        choose(t, LOCAL, "$31")
        t.wait(lambda: t.state()["workspace"] == "$31" and t.state()["ready"], "The last local session opens")
        t.settle()
        t.shot("local")
        t.check(abs(top() - before) < 1, "Bravo's header stays in place")
        t.check(all(key != row for key, _ in t.state()["hits"]["panels"][panel]["hits"]), "Bravo stays folded")
        t.click(t.button(panel, header))
        t.wait(lambda: any(key == row for key, _ in t.state()["hits"]["panels"][panel]["hits"]),
               "Bravo expands before scrolling")
        t.scroll(-3, lines=True)
        t.wait(lambda: any(key == row and box[3] >= 31 for key, box in t.state()["hits"]["panels"][panel]["hits"]),
               "The full Bravo session row is visible")
        t.settle()
        before = top()
        local_name = listed(t, LOCAL)["sessions"][0]["name"]

        def menu():
            t.click(t.button(panel, row), button="right")
            t.wait(lambda: t.has("title-context-menu-0"), "Bravo's menu opens here")
            t.need(t.state()["workspace"] == "$31", "The local session stays in front")

        menu()
        t.shot("peer-menu")
        t.keys("escape")
        t.wait(lambda: not t.has("title-context-menu-0"), "Dismiss without switching")
        menu()
        t.click("title-context-menu-0")
        t.wait(lambda: t.has("session-name-edit"), "Edit the background session in place")
        t.type("Away")
        t.keys("enter")
        t.wait(lambda: listed(t, bravo.url)["sessions"][0]["name"] == "Away", "Bravo accepts the rename")
        t.check(listed(t, LOCAL)["sessions"][0]["name"] == local_name, "Local $1 keeps its name")
        menu()
        t.click([e for e in t.elements() if e.shown and "context-menu-" in e.name][-1])
        t.wait(lambda: t.has("close-dialog"), "Confirm before ending Bravo's session")
        t.click("cancel-close")
        t.wait(lambda: not t.has("close-dialog"), "Cancel leaves both servers running")
        t.check(t.state()["workspace"] == "$31", "The menu actions kept the local session in front")
        choose(t, bravo.url)
        arrives(t, there, "Bravo")
        t.settle()
        t.check(abs(top() - before) < 1, "The expanded list stays in place on return")
        t.shot("expanded")
        t.say("End only a disposable local session from Bravo")
        t.click(t.button(panel, f"session-{LOCAL}-$30"), button="right")
        t.wait(lambda: t.has("title-context-menu-0"), "Local session menu opens on Bravo")
        t.click([e for e in t.elements() if e.shown and "context-menu-" in e.name][-1])
        t.wait(lambda: t.has("close-dialog"), "Confirm the local session")
        t.settle()
        def title():
            x, y, w, _ = t.find("close-dialog").bounds
            return t.pixels(t.capture(draw=True), (x + 15, y + 4, w - 30, 46)).tobytes()

        old_title = title()
        t.gft("session", "rename", "-t", "$30", "Updated from home")
        t.wait(lambda: any(s["name"] == "Updated from home" for s in listed(t, LOCAL)["sessions"]),
               "The local inventory changes while the dialog is open")
        t.wait(lambda: title() != old_title, "The confirmation follows the current peer inventory")
        t.shot("updated-peer")
        t.click("confirm-close")
        t.wait(lambda: not t.has("close-dialog") and len(listed(t, LOCAL)["sessions"]) == 30,
               "The local peer confirms the kill")
        t.check(shell(t) == there and listed(t, bravo.url)["sessions"][0]["name"] == "Away",
                "Bravo's session stays in front")
    finally:
        bravo.close()
        bravo.server.__exit__(None, None, None)
