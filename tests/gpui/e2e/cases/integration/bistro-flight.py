"""Fourteen sessions at the nine places of Bistro."""
import math
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parents[1] / "bistro-world"))
from _bistro import choose, enter, flight, go, index, same, sessions  # noqa: E402

PLACES = 9
TIMEOUT = 480
SETUP = {"client": "[effects.behavior]\nidle_after = 1.0\n"}  # Typing zooms in: back out soon.


def play(t):
    enter(t)
    shells, rests = sessions(t, 14), []
    t.say("Fourteen sessions at nine places")
    for i in range(14):
        state = go(t, i)
        t.run(f"echo PLACE_$(({i}+100))", expect=f"PLACE_{i + 100}")
        state = t.settle(40)
        t.check(all(not same(state, r) for r in rests[:PLACES]) if i < PLACES else same(state, rests[i % PLACES]),
                f"Session {i + 1} {'has a view of its own' if i < PLACES else f'shares place {i % PLACES + 1}'}")
        rests.append(state)
        t.shot(f"place-{i + 1:02}")
    t.say("A pinched view is kept")
    first = go(t, 0)
    x, y, w, h = first["area"]
    t.move((x + w * .35, y + h * .3))
    t.pinch(1.25)
    pinched = t.settle(40)
    t.check(abs(pinched["view"]["scale"] / first["view"]["scale"] - 1.25) < .03, "The pinch zooms once")
    flight(t, lambda: choose(t, 1), "To session 2")
    t.check(same(t.state(), rests[1]), "Session 2 has its own view")
    flight(t, lambda: choose(t, 0), "Back to session 1")
    t.check(same(t.state(), pinched), "Session 1 has its pinched view")
    t.say("From session 14 to 13, and a change of mind")
    go(t, 13)
    flight(t, lambda: choose(t, 12), "To session 13")
    t.shot("session-13")

    def turn_back():
        choose(t, 13)
        eyes = [rests[i]["camera"]["eye"] for i in (12, 13)]
        t.wait(lambda: math.dist(t.state()["camera"]["eye"], eyes[0]) > math.dist(*eyes) * .3, "The camera is well on its way", 20)
        t.action("PreviousSession")
        t.check("session" in t.state()["moving"], "Session 13 is chosen again while the camera flies")

    flight(t, turn_back, "To session 14, then 13 again")
    t.check(index(t) == 12 and same(t.state(), rests[12]), "Session 13 is open at its place")
    t.run("echo AFTER_$((40+2))", expect="AFTER_42")
    for i in range(14):
        go(t, i)
        pane, shell = shells[i]
        t.need(t.state()["pane"] == pane and t.pid(pane) == shell, f"Session {i + 1} has its own shell")
