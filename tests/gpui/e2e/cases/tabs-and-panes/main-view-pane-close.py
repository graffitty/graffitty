import time

SETUP = {"client": '''[effects.behavior]
enter_duration = 0.25
idle_after = 2.0
leave_duration = 0.6
[effects.camera]
zoom_mode = "typing"
zoom = 1.8
[effects.sheet]
typing_shape = "flat"
'''}


def play(t):
    t.labelled_tabs("MAIN VIEW")
    source = t.state()["pane"]
    pid = t.pid(source)
    main = at_rest(t)
    for world in ("flat-3d", "flat-2d"):
        t.set_world(world)
        main = at_rest(t)
        whole = t.rect(source)
        for cycle in (1, 2):
            t.say(f"{world}: split above, then close the new pane (round {cycle})")
            top = above(t, source, main)
            close(t, top)
            t.check(t.state()["pane"] == source, "The first terminal has the keyboard")
            start, zoomed = time.monotonic(), False
            while time.monotonic() - start < .6:  # Typing would zoom within a quarter second.
                zoomed |= t.state()["view"]["scale"] > 1.01
            t.check(not zoomed, "Closing does not count as typing")
            still_main(t, main)
            t.check(t.rect(source) == whole, "The first pane fills Main View again")
            type_and_return(t, main)
            t.check(t.pid(source) == pid, "Its shell is the same process")

        t.say(f"{world}: close a pane during the typing zoom, with two others left")
        right = t.split(source)
        right_pid, rects = t.pid(right), t.state()["rects"]
        top = above(t, source, main)
        t.type("echo closing-zoom", enter=True)
        typed = time.monotonic()
        t.wait(lambda: t.state()["view"]["scale"] > 1.3, "Typing zooms the camera in")
        t.action("ClosePane")  # The title bar is moving with the camera.
        seen, idle = glide_home(t, main)
        t.need(top not in t.tab_panes(), "The pane closes")
        t.check(t.state()["pane"] == source, "The nearest pane has the keyboard")
        t.check(seen[0][1]["scale"] > 1.3, "Closing does not snap the zoom away")
        # The zoom starts to end as the typed pane loses focus
        # (adaptive.rs, focus_loss_cancels_without_snapping_...).
        t.check(idle - typed < 2.6, f"Closing does not prolong the zoom (it ends {idle - typed:.1f} s after typing)")
        smooth(t, seen, "Closing during the zoom")
        still_main(t, main)
        t.check(t.state()["rects"] == rects, "The two panes get their tiles back")
        type_and_return(t, main)
        t.check(t.pid(source) == pid and t.pid(right) == right_pid, "Both shells are the same processes")
        t.shot(world)
        close(t, right)
        at_rest(t)


def at_rest(t):
    t.wait(lambda: t.state()["raised"] is None and not t.state()["moving"] and abs(t.state()["view"]["scale"] - 1) < 1e-4,
           "The view rests", quiet=True)
    return t.settle()["view"]


def above(t, source, main):
    before = t.tab_panes()
    t.click(t.find(f"terminal-surface-{source}"))
    t.wait(lambda: t.state()["pane"] == source, "The first pane has the keyboard", quiet=True)
    # Right-clicking the split icon is checked by pane-icon-directions.
    t.action("NewPaneAbove")
    t.wait(lambda: len(t.tab_panes()) == len(before) + 1, "A pane opens", quiet=True)
    t.settle()
    top = next(p for p in t.tab_panes() if p not in before)
    t.check(t.rect(top)[1] + t.rect(top)[3] < t.rect(source)[1], "The new pane is above the first")
    t.check(t.state()["pane"] == top, "It has the keyboard")
    still_main(t, main, "Splitting")
    return top


def close(t, pane):
    t.header(pane, "close")
    t.wait(lambda: t.state()["closing"] or pane not in t.tab_panes(), "Close acts", quiet=True)
    if t.state()["closing"]:
        t.keys("enter")
    t.wait(lambda: pane not in t.tab_panes(), "The pane closes")


def still_main(t, main, what="Closing"):
    now = at_rest(t)
    t.check(t.state()["framing"] == "Main", f"{what} keeps Main View selected")
    t.check(all(abs(now[k] - main[k]) < 1 for k in "xy"), f"{what} leaves the view exactly where it was")


def type_and_return(t, main):
    before = time.monotonic(), t.state()["view"], time.monotonic()
    # The zoom follows the cursor, so keep it near the title bar.
    t.type("clear; echo main-view", enter=True)
    seen, _ = glide_home(t, main, before, look=lambda: zoomed_in(t))
    smooth(t, seen, "Typing and returning")
    still_main(t, main, "Typing")


def zoomed_in(t):
    t.check(t.state()["framing"] == "Main", "Main View stays the base of the zoom")
    y = t.box(t.state()["pane"])[1]
    # Beside other tiles the typed pane itself also grows, past the top edge
    # (scene-core pane_zoom.rs, typing_growth_pins_tile_edges_...).
    t.check(len(t.tab_panes()) > 1 or y >= t.state()["area"][1] - 1, "The title bar stays below the tab bar")


def glide_home(t, main, before=None, look=None):
    """Record the view until it is back; also when it began to return."""
    seen, idle, peak = [before] if before else [], None, 0
    looked = time.monotonic()
    deadline = looked + 12
    while peak < 1.3 or abs(seen[-1][1]["scale"] - 1) > 1e-4:
        if time.monotonic() > deadline:
            t.need(False, f"The view zooms in and returns to Main View (largest zoom {peak:.2f})")
        asked = time.monotonic()
        # A new view appeared after the last look and before this answer.
        view = t.state()["view"]
        now = time.monotonic(), view, looked
        looked = asked
        if not seen or now[1] != seen[-1][1]:
            seen.append(now)
        peak = max(peak, now[1]["scale"])
        idle = idle or (now[0] if now[1]["scale"] < peak - .05 else None)
        if look and peak > 1.3:
            look()
            look = None
        time.sleep(.004)
    return seen, idle


def smooth(t, seen, what):
    """The rule for a jump cut: one frame moves
    2.5 times faster than those around it, far enough to see. The app does not
    tell when it drew: each view appeared between two looks. A frame is a cut
    only if it is too fast whatever the exact times were."""
    change = [abs(b[1]["scale"] - a[1]["scale"]) for a, b in zip(seen, seen[1:])]
    slowest = [c / max(b[0] - a[2], 1 / 120) for c, a, b in zip(change, seen, seen[1:])]
    fastest = [c / max(b[2] - a[0], 1 / 120) for c, a, b in zip(change, seen, seen[1:])]
    path, cuts = sum(change), []
    for i in range(3, len(change) - 2):
        near = max(fastest[i - 3:i] + fastest[i + 1:i + 3])
        if change[i] > max(path * .01, .005) and slowest[i] > 2.5 * near:
            cuts.append(f"{change[i]:.3f}, {slowest[i] / max(near, 1e-9):.1f} times as fast as the frames around it")
    t.check(len(change) > 8 and not cuts, f"{what}: no jump cut in {len(change)} frames {cuts or ''}")
