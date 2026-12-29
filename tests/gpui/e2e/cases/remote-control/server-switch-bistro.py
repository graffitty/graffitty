"""Two sessions named $1 get different places in one Bistro scene."""
import runpy
from pathlib import Path

stay = runpy.run_path(str(Path(__file__).with_name("servers-stay-connected.py")))
Computer, add, choose, shell, LOCAL, arrives = (
    stay[k] for k in ("Computer", "add", "choose", "shell", "LOCAL", "arrives")
)
SETUP = {"client": '[effects]\nprofile = "world"\n[terminal.background]\nalpha = 0.25\n'}
same = runpy.run_path(str(Path(__file__).parents[1] / "bistro-world/_bistro.py"))["same"]
scenery = runpy.run_path(str(Path(__file__).parents[1] / "tabs-and-panes/tab-move-world-place.py"))["scenery"]


def play(t):
    bravo = Computer(t, "Bravo")
    try:
        here = shell(t)
        add(t, bravo, 0)
        t.wait(lambda: t.state()["ready"] and shell(t) != here, "Bravo connects", 20)
        there = shell(t)
        with t.hold_load("terrain"):
            t.open_bistro(wait=False)
            t.wait(lambda: t.state()["world_loading"], "Bistro is loading on Bravo")
            for group, pid, name in ((LOCAL, here, "Home"), (bravo.url, there, "Bravo"), (LOCAL, here, "Home")):
                choose(t, group)
                arrives(t, pid, name)
                state = t.state()
                t.need(state["world"] == "bistro" and state["world_loading"],
                       f"Bistro is still loading on {name}")
        t.wait(lambda: not t.state()["world_loading"], "Bistro finishes loading on Home", 60)
        t.wait_bistro()
        t.check(t.state()["world"] == "bistro" and t.state()["camera"], "Home shows the loaded scene")
        t.shot("loaded-on-home")
        choose(t, bravo.url)
        arrives(t, there, "Bravo")
        t.wait_bistro()
        t.shot("bravo")
        away, start = t.capture(), t.state()
        with t.slow_motion():
            choose(t, LOCAL)
            t.wait(lambda: "session" in t.state()["moving"], "The session flight starts")
            t.wait(lambda: not same(start, t.state(), .05), "The camera leaves Bravo", 15)
            midway = t.state()
            t.shot("in-flight")
        arrives(t, here, "Home")
        home = t.settle(60)
        t.check(not same(start, home, .1), "Matching session IDs have distinct camera positions")
        t.check(not same(midway, home, .05), "The camera passes through an intermediate view")
        t.check(t.state()["world"] == "bistro", "The local session stays in Bistro")
        t.check(t.changed(away, scenery(t)) > .1, "The two sessions have different scenery")
        t.shot("home")
        choose(t, bravo.url)
        arrives(t, there, "Bravo")
        t.check(same(start, t.settle(60)), "The camera returns to Bravo's place")
        t.check(t.state()["world"] == "bistro", "Bravo stays in Bistro")
        t.check(t.changed(away, scenery(t)) < .02, "Bravo returns to its original place")
        t.shot("return")
    finally:
        bravo.close()
        bravo.server.__exit__(None, None, None)
