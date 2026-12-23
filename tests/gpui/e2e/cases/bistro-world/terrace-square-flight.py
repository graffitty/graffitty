"""The terrace and the square are places 6 and 7, and again 15 and 16."""
from _bistro import choose, enter, flight, go, obstructed, same, sessions

TIMEOUT = 400


def play(t):
    enter(t)
    sessions(t, 16)
    t.say("Between the terrace and the square")
    place = {15: t.state()}
    place[14] = go(t, 14)
    t.check(not same(place[14], place[15]), "They are two places")
    for source, target, label in ((14, 15, "Terrace to square"), (15, 14, "Square to terrace"), (5, 6, "Session 6 to 7")):
        go(t, source)
        frames = flight(t, lambda: choose(t, target), label)
        eyes = [f["camera"]["eye"] for f in frames]
        way = [eyes[-1][0] - eyes[0][0], eyes[-1][2] - eyes[0][2]]
        size = sum(v * v for v in way) ** .5
        back = min(((b[0] - a[0]) * way[0] + (b[2] - a[2]) * way[1]) / size for a, b in zip(eyes, eyes[1:]))
        t.check(back > -.01, f"{label}: the camera never steps back ({back:.3f} m)")
        t.check(max(e[1] for e in eyes) > max(eyes[0][1], eyes[-1][1]), f"{label}: it rises on the way")
        at = obstructed(t, [*eyes[::4], eyes[-1]])
        t.check(at is None, f"{label}: it keeps 15 cm clear of the scenery" + (f" (not at {at})" if at else ""))
        t.shot(label.lower().replace(" ", "-"))
    t.check(same(t.state(), place[15]), "Session 7 has the place of session 16")
