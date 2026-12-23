"""Whether the light looks right needs a person: look at the saved pictures."""
from _bistro import choose, enter, flight, go, index, same, sessions

TIMEOUT = 400


def play(t):
    enter(t)
    t.say("Nine sessions at nine places")
    sessions(t, 9)
    go(t, 0)
    t.shot("place-1")
    rests = [t.state()]
    for i in range(1, 9):
        frames = flight(t, lambda: choose(t, i), f"To place {i + 1}")
        if i == 2:
            a, b = frames[0]["camera"]["eye"], frames[-1]["camera"]["eye"]
            way = [y - x for x, y in zip(a, b)]
            along = [sum(m * (q - p) for m, p, q in zip(way, f["camera"]["eye"], g["camera"]["eye"])) for f, g in zip(frames, frames[1:])]
            t.check(min(along) > -.01, "Place 2 to 3 never doubles back")
        t.check(index(t) == i and not any(same(t.state(), r) for r in rests), f"Place {i + 1} is somewhere else")
        rests.append(t.state())
        t.shot(f"place-{i + 1}")
    flight(t, lambda: choose(t, 0), "From place 9 to 1")
    t.check(same(t.state(), rests[0]), "Place 1 is as it was")

    t.say("Choose another session on the way")
    go(t, 8)

    def redirect():
        choose(t, 0)
        start = t.state()["camera"]
        t.wait(lambda: t.state()["camera"] != start, "The camera leaves", quiet=True)
        choose(t, 6)
        t.check("session" in t.state()["moving"], "Session 7 is chosen while the camera flies")

    flight(t, redirect, "Redirected to place 7")
    t.check(index(t) == 6 and same(t.state(), rests[6]), "The camera lands at place 7")

    t.say("A pinched view is kept")
    x, y, w, h = t.state()["area"]
    before = t.state()["view"]["scale"]
    t.move((x + w * .45, y + h * .45))
    t.pinch(1.2)
    saved = t.settle(30)
    t.check(abs(saved["view"]["scale"] / before - 1.2) < .01, "The pinch zooms to 1.2")
    flight(t, lambda: choose(t, 7), "From the pinched view")
    flight(t, lambda: choose(t, 6), "Back to the pinched view")
    t.check(same(t.state(), saved) and t.state()["view"] == saved["view"], "Place 7 has its pinched view again")

    t.say("Resize the window during a flight")

    def resized():
        choose(t, 0)
        start = t.state()["camera"]
        t.wait(lambda: t.state()["camera"] != start, "The camera leaves", quiet=True)
        t.ask("resize", width=950, height=1000)
        t.check("session" in t.state()["moving"], "The window changes while the camera flies")

    frames = flight(t, resized, "Resized on the way")
    t.check(t.state()["size"] == [950, 1000] and index(t) == 0, "The camera lands in the taller window")
    t.check(same(frames[-1], t.state(), .02) and abs(frames[-1]["camera"]["lens"] / t.state()["camera"]["lens"] - 1) < .005, "Nothing snaps after the landing")
    t.shot("resized")
