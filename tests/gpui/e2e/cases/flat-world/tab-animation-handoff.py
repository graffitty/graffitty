from _camera import landing
from _pictures import crop, edges, marks, off, shift

TIMEOUT = 400
SETUP = {"client": '[effects.camera]\nzoom = 1.0\n[effects.sheet]\ntyping_shape = "flat"\n'}


def play(t):
    t.open_tabs(2)
    tabs = t.order()
    for world in ("flat-3d", "flat-2d"):
        for index in (1, 0):
            if t.state()["tab"] != tabs[index]:
                t.select_tab(index)
            t.set_world(world)
            t.action("FitToMainView")
            t.type("clear; printf 'HANDOFF ALIGNMENT 0123456789\\nSECOND LINE 0123456789\\n'", enter=True)
            pane = t.state()["pane"]
            t.wait(lambda: "SECOND LINE 0123456789" in t.text(pane), "The printed lines are shown", quiet=True)
            t.settle(30)
        for index, leaving, arriving in ((1, "first", "second"), (0, "second", "first")):
            t.say(f"{world}: switch from the {leaving} tab to the {arriving}")

            def boxes(state):
                x, y, w, _ = state["rects"][f"t{state['pane']}"]
                return (x + 8, y + 36, 420, 50), (x + 4, y + 2, 300, 30)

            def arrived(f):
                # A jump on landing never matches, however late the picture, and fails below.
                lines, title = boxes(f.end)
                last, landed = f.pictures[-1], f.landed
                return all(shift(crop(t, last, box), crop(t, landed, box))[0] == (0, 0) for box in (lines, title)) and marks(crop(t, landed, title), crop(t, last, title)) > .97

            f = landing(t, tabs[index], (0, .21), arrived)
            t.check(f.flying[0], "The switch is animated from the first picture after the click")
            for name, picture in (("before", f.before), ("first", f.pictures[0]), ("middle", f.pictures[1]), ("last", f.pictures[-1]), ("landed", f.landed)):
                picture.save(t.folder / f"{world}-to-{arriving}-{name}.png")
                t.shots.append(f"{world}-to-{arriving}-{name}.png")

            def handoff(a, b, state, label):
                lines, title = boxes(state)
                one, two = crop(t, a, lines), crop(t, b, lines)
                moved, _ = shift(one, two)
                t.check(moved == (0, 0), f"{label}: the text does not shift ({moved} pixels)")
                sharp = edges(one), edges(two)
                t.check(sharp[0] > .02 and min(sharp) > max(sharp) * .9, f"{label}: the text neither vanishes nor blurs ({sharp[0]:.3f} then {sharp[1]:.3f})")
                one, two = crop(t, a, title), crop(t, b, title)
                kept = marks(one, two)
                t.check(kept > .97 and shift(one, two)[0] == (0, 0), f"{label}: the title bar stays as it is ({kept:.0%} of it)")

            handoff(f.before, f.pictures[0], f.start, f"As the {leaving} tab leaves")
            middle = f.pictures[1]
            for state, still, label in ((f.start, f.before, f"Midway, the {leaving} tab has left its place"),
                                        (f.end, f.landed, f"Midway, the {arriving} tab has not reached its place")):
                lines, title = boxes(state)
                kept, unlike = marks(crop(t, still, title), crop(t, middle, title)), off(crop(t, still, lines), crop(t, middle, lines))
                t.check(kept < .5 and unlike > .02, f"{label} ({kept:.0%} of its title, text {unlike:.3f} unlike)")
            # Reversed, so that marks of the leaving tab would show as extra.
            handoff(f.landed, f.pictures[-1], f.end, f"As the {arriving} tab lands")
