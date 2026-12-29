"""Change the window's world while a second server is connected."""
import runpy
from pathlib import Path

switch = runpy.run_path(str(Path(__file__).with_name("server-switch-animation.py")))
Computer, add, choose, shell, LOCAL, SETUP, flies = (
    switch[k] for k in ("Computer", "add", "choose", "shell", "LOCAL", "SETUP", "flies")
)


SETUP = {**SETUP, "args": ["--no-tabfx", "--render-scale=0.75", "--motion-render-scale=0.5", "--no-focus-skip"]}


def play(t):
    def check_launch(label, flagged=True):
        state = t.state()
        expected = ("none", [.75, .5], True) if flagged else ("push_pull", [1, 1], False)
        actual = (state["tab_effect"], state["scenery_scales"], state["no_focus_skip"])
        t.check(actual == expected, f"{label} keeps this window's launch settings ({actual})")

    bravo = Computer(t, "Bravo")
    charlie = None
    try:
        here = shell(t)
        check_launch("Home")
        t.set_world("flat-2d")
        add(t, bravo, 0)
        t.wait(lambda: t.state()["ready"] and shell(t) != here, "Bravo connects", 20)
        there = shell(t)
        check_launch("Bravo")
        t.settle()
        t.set_world("flat-3d")
        t.settle()
        flies(t, lambda: choose(t, LOCAL), here, "Home")
        t.check(t.state()["world"] == "flat-3d", "Home keeps Bravo's Flat 3D world")
        check_launch("Returning Home")
        t.shot("home")
        with t.slow_motion():
            choose(t, bravo.url)
            t.wait(lambda: "session" in t.state()["moving"] and shell(t) == there, "Bravo starts to arrive")
            choose(t, LOCAL)
        t.wait(lambda: t.state()["ready"] and shell(t) == here, "Home interrupts the flight")
        t.settle()
        t.check(t.state()["world"] == "flat-3d", "The interrupted flight lands in Flat 3D")
        t.set_world("flat-2d")
        t.action("SessionTransitionNone")
        choose(t, bravo.url)
        t.wait(lambda: shell(t) == there, "Bravo returns")
        t.check("session" not in t.state()["moving"], "The transition stays disabled")
        t.check(t.state()["world"] == "flat-2d", "Bravo keeps Home's Flat 2D world")
        t.shot("bravo")

        choose(t, LOCAL)
        t.wait(lambda: t.state()["ready"] and shell(t) == here, "Home returns")
        first = t.windows()[0]["id"]
        t.action("NewWindow")
        t.window = t.wait(lambda: next((w["id"] for w in t.windows() if w["desktop"] and w["id"] != first), None),
                          "A second local window opens")
        second = t.window
        t.wait(lambda: t.state()["ready"], "The second window has a terminal")
        check_launch("Second window", False)
        charlie = Computer(t, "Charlie")
        add(t, charlie, 0)
        t.window = second
        t.wait(lambda: t.state()["server"] == charlie.url and t.state()["ready"], "Charlie connects in the second window", 20)
        t.settle()
        other = shell(t)
        t.set_world("flat-2d")
        t.window = first
        t.ask("activate")
        t.set_world("flat-3d")
        choose(t, bravo.url)
        t.wait(lambda: t.state()["ready"] and shell(t) == there, "The first window switches to Bravo")
        t.settle()
        t.check(t.state()["world"] == "flat-3d" and t.state()["wall"] is not None,
                "Bravo draws the first window's Flat 3D wall")
        check_launch("First window")
        t.shot("first-window")
        t.window = second
        t.ask("activate")
        t.settle()
        t.check(t.state()["server"] == charlie.url and shell(t) == other and t.state()["world"] == "flat-2d",
                "The other window keeps Charlie's shell and Flat 2D")
        check_launch("Charlie", False)
        t.shot("separate-worlds")
    finally:
        for computer in (bravo, charlie):
            if computer is not None:
                computer.close()
                computer.server.__exit__(None, None, None)
