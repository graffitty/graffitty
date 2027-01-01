"""A status strip stays beside its pane through a tab switch, wherever the
camera of its tab is."""
import time

from _camera import seen


def play(t):
    t.set_world("flat-2d")
    near = t.state()["pane"]
    t.open_tabs(2)
    far = t.state()["pane"]
    t.set_tiling(False)
    t.set_physics(False)
    left, top, width, height = t.state()["area"]
    # Far from Main View, so the sheet's centre is far from the window's.
    t.place(far, left + width * .6, top + height * 2.2, width * .8, height * .8)
    t.settle()

    def overview():
        t.move((left + width / 2, top + height / 2))
        t.pinch(.4 / t.state()["view"]["scale"])
        t.settle()

    overview()
    x, y, w, h = t.state()["rects"][f"t{far}"]
    at = seen(t.state(), x + w / 2, y + h / 2)
    t.pan(left + width / 2 - at[0], top + height / 2 - at[1])
    t.settle()
    t.action("PreviousTab")
    t.settle()
    overview()

    def places():
        """Each strip's place beside its pane, in pane widths."""
        return {pane: [(strip[0] - owner[0]) / owner[2], (strip[1] - owner[1]) / owner[2], strip[2] / owner[2], owner[2]]
                for pane, strip, owner in t.state()["drawn_strips"]}

    for act, label in (("NextTab", "to the far tab"), ("PreviousTab", "back")):
        before = places()
        frames = []
        with t.slow_motion():
            t.action(act)
            end = time.monotonic() + 15
            while time.monotonic() < end:
                frames.append(places())
                if len(frames) > 4 and not t.state()["moving"]:
                    break
        t.settle()
        rest = before | places()
        t.need({f"t{near}", f"t{far}"} <= rest.keys(), f"Both tabs show a strip ({label})")
        for pane, still in rest.items():
            moving = [at[pane] for at in frames if pane in at and abs(at[pane][3] - still[3]) > 4]
            t.need(len(moving) >= 3, f"{pane} is seen while it zooms {label} ({len(moving)} frames)")
            worst = max(abs(now - then) * at[3] for at in moving for now, then in zip(at[:3], still))
            t.check(worst < 1, f"{pane}'s strip stays beside its pane {label} (off by {worst:.1f} px at most)")
