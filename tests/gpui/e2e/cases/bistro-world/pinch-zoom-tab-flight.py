"""GPUI gives each session a place, which its tabs share: a tab switch stays
there (unit test `fourteen_bistro_tabs_in_one_session_keep_the_same_authored_surface_without_flight`),
and the camera flies between sessions. Both keep a pinched view."""
from _bistro import choose, enter, flight, same, sessions


def play(t):
    enter(t)
    world = t.state()["world"]
    t.open_tabs(2)
    t.check(t.state()["world"] == world, "The new tab stays in Bistro")
    t.settle(30)
    second, tabs = t.state(), t.order()
    t.select_tab(0)
    first = t.settle(30)
    t.check(same(first, second), "Both tabs are at the same place")

    def pinch(factor):
        t.move((x + w * .35, y + h * .3))
        before = t.state()["view"]["scale"]
        t.pinch(factor)
        now = t.settle(30)
        t.check(abs(now["view"]["scale"] / before - factor) < .03, "One gentle pinch zooms in")
        return now

    t.say("Pinch the first tab, and visit the second")
    x, y, w, h = first["area"]
    pinched = pinch(1.25)
    t.shot("pinched")
    for index, expected, label in ((1, second, "The second tab has its own view"), (0, pinched, "The first tab has its pinched view")):
        scales = []
        with t.slow_motion():
            t.click(t.find(f"tab-{tabs[index]}").at(.3))
            t.wait(lambda: t.state()["moving"], "The switch begins", quiet=True)
            t.wait(lambda: scales.append(t.state()["view"]["scale"]) or not t.state()["moving"], "It lands", 20, quiet=True)
        steps = [b - a for a, b in zip(scales, scales[1:])]
        way = expected["view"]["scale"] - scales[0]
        t.check(len(scales) > 10 and all(s * way >= -.0005 for s in steps) and max(map(abs, steps)) < abs(way) * .5 + .001, f"The zoom changes in one motion ({len(scales)} samples)")
        now = t.settle(30)
        t.check(same(now, expected) and now["view"] == expected["view"], label)

    t.say("Fly to another session and back")
    sessions(t, 2)
    other = t.state()
    t.check(not same(other, pinched), "The other session is somewhere else")
    flight(t, lambda: choose(t, 0), "Back to the pinched view")
    t.check(same(t.state(), pinched) and t.state()["view"] == pinched["view"], "It is as it was")
    flight(t, lambda: choose(t, 1), "To the other session")
    t.check(same(t.state(), other) and t.state()["view"] == other["view"], "Its own view is unchanged")
