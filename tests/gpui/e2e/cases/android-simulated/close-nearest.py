from _touch import TOUCH, beside, no_physics, released, split, zoom

SETUP = TOUCH


def play(t):
    far = t.state()["pane"]
    t.gft("pane", "list")  # Reads the shell's environment before any pane moves.
    no_physics(t)
    near = split(t, far, beside(t))
    closing = split(t, near, beside(t))
    t.set_tiling(False)
    t.say("Three floating panes: one far away, one near")
    t.place(far, -1800, 100, 400, 300)
    # Its middle is at the window's edge once the pane to close is centred at .6x.
    t.place(near, 1500 - t.state()["area"][2] / 1.2, 100, 400, 300)
    t.place(closing, 1500, 100, 400, 300)
    t.action("FitToPane")
    state = t.settle()
    t.check(state["pane"] == closing, "The pane to close has the keyboard")
    zoom(t, .6 / state["view"]["scale"])
    view, before = t.settle()["view"], t.box(near)
    t.check(abs(view["scale"] - .6) < .03, f"The view is zoomed to {view['scale']:.2f}")
    left, top, width, height = t.state()["area"]
    # `reveal_delta` in crates/workspace-core/src/navigation.rs:
    # a pane in full view stays put and any other is centred.
    t.check(before[0] < left, "The near pane is partly off screen")
    want = left + width / 2 - before[0] - before[2] / 2, top + height / 2 - before[1] - before[3] / 2
    pids = {p: t.pid(p) for p in (far, near)}
    t.say("Close the focused pane")
    # Panes this small on screen hide their header buttons.
    t.action("ClosePane")
    t.wait(lambda: t.state()["closing"] or closing not in t.tab_panes(), "The close command acts", quiet=True)
    if t.state()["closing"]:
        t.keys("enter")
    t.wait(lambda: closing not in t.tab_panes(), "The focused pane closes")
    seen = [t.state()]
    while len(seen) < 40 or seen[-1]["moving"]:
        seen.append(t.state())
    t.settle()
    t.check(t.state()["pane"] == near, "Focus goes to the nearest survivor")
    drift = max(abs(s["view"]["scale"] - view["scale"]) for s in seen)
    t.check(drift < .001, f"Closing pans without zooming (off by {drift:.4f})")
    t.check(not any(s["raised"] for s in seen), "Closing starts no typing effect")
    after = t.box(near)
    moved = after[0] - before[0], after[1] - before[1]
    t.check(all(abs(a - b) < 3 for a, b in zip(moved, want)),
            f"The view moves just enough to show it ({moved[0]:.0f}, {moved[1]:.0f}; expected {want[0]:.0f}, {want[1]:.0f})")
    t.check(all(t.pid(p) == pid for p, pid in pids.items()), "Both survivors keep their shells")
    released(t, far)
