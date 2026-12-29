"""Follow the painted scale and origin through a shell exit."""
import math
from _camera import Flight
from _pictures import MAGENTA, Spot, block

SETUP = {"client": '''[effects.behavior]
idle_after = 1.2
[effects.camera]
zoom_mode = "adaptive"
adaptive_group = { main_view = false }
adaptive_zoom_in_seconds = 2.0
adaptive_zoom_out_seconds = 2.0
tilt_limit_deg = 0.0
[effects.terminal.typing_pane_zoom]
scale = 1.0
'''}


def play(t):
    t.set_world("flat-2d")
    source = t.state()["pane"]
    t.settle()
    for phase in ("rest", "enter", "leave", "pan", "off"):
        if phase == "pan":
            last_in_tab(t, source)
        if phase == "off":
            t.relaunch('[effects]\nprofile = "off"\n')
            t.settle()
        right = t.split(source)
        t.need(t.state()["pane"] == right, "The new terminal has focus")
        if phase == "pan":
            t.set_physics(False)
            t.set_tiling(False)
            t.place(source, -460, 150, 400, 300)
            t.place(right, 640, 150, 400, 300)
            t.settle(20)
            t.move(t.find(f"pane-{right}"))
            t.pinch(.8)
            base = t.settle()["view"]
        if phase in ("enter", "leave", "pan"):
            t.run("echo ready-$((2+2))", right, "ready-4")
            t.wait(lambda: t.state()["view"]["scale"] > 1.3, "Typing zooms in")
            if phase == "leave":
                peak = 1.3

                def returning():
                    nonlocal peak
                    scale = t.state()["view"]["scale"]
                    peak = max(peak, scale)
                    return scale < peak - .15

                t.wait(returning, "The camera is returning to rest")
        t.say(f"Ctrl+D during {phase}")
        # Slow the separate 300 ms reveal so it gets enough painted frames
        # even under load. Adaptive zoom always runs at real speed.
        with t.slow_motion(3 if phase == "pan" else 1):
            flight = Flight(t, lambda: t.keys("ctrl+d"), seconds=20)
        t.shot(phase)
        frames = [flight.start] + [f for _, f in flight.frames if f["frames"] != flight.start["frames"]]
        closed = next((i for i, f in enumerate(frames) if f["pane"] == source), None)
        t.need(closed and right not in t.tab_panes(), "The original terminal receives focus")
        views = [f["view"] for f in frames]
        scales = [v["scale"] for v in views]
        # The lens interpolates inverse scale and the sheet point at
        # the screen center. Each frame consumes at most 50 ms of the
        # two-second decay. The target lies between the base and 3x.
        w, h = frames[0]["size"]

        def center(view):
            return ((w / 2 - view["x"]) / view["scale"], (h / 2 - view["y"]) / view["scale"])

        cuts = []
        for a, b in zip(frames, frames[1:]):
            n = b["frames"] - a["frames"]
            u, v = a["view"], b["view"]
            weight = 1 - 2 ** (-10 * .05 * n / 2)
            span = 1 / (base["scale"] if phase == "pan" else 1) - 1 / 3
            lens_step = abs(1 / u["scale"] - 1 / v["scale"])
            if lens_step > span * weight + .001 or math.dist(center(u), center(v)) > 320 * n:
                cuts.append((u, v))
        t.check(not cuts, f"{phase} keeps scale and position continuous across {len(views)} frames {cuts[:1]}")
        if phase == "off":
            t.check(all(v == views[0] for v in views), "With effects off the camera never moves")
        else:
            t.check(max(scales[closed:]) > max(1.2, scales[0] + .05),
                    f"The survivor gets a fresh zoom interval ({scales[0]:.2f} to {max(scales[closed:]):.2f})")
        end = t.settle(20)["view"]
        if phase == "pan":
            t.check(abs(end["scale"] - base["scale"]) < .001 and end["x"] > base["x"] + 100,
                    "The deliberate view pans to the survivor at the original scale")
            t.action("FitToMainView")
            t.set_tiling(True)
            t.settle()
        else:
            t.check(abs(end["scale"] - 1) < .001, "The camera returns to Main View")


def last_in_tab(t, source):
    t.open_tabs(2)
    t.set_world("flat-2d")
    t.settle()
    t.type(block(1, 6, 1, 8, MAGENTA), enter=True)
    # Finish the shell redraw before measuring. A fresh keystroke now
    # zooms toward the painted block with the prompt empty for Ctrl+D.
    t.wait(lambda: Spot(t, t.capture(draw=True), MAGENTA).box, "The terminal paints its marker")
    t.settle(20)
    t.type(" ")
    t.keys("backspace")
    t.wait(lambda: t.state()["view"]["scale"] > 2.2, "The last terminal in the new tab zooms in")
    # The state already names the destination during a tab transition.
    # Measure the departing terminal directly on the painted frames.
    with t.slow_motion(10):
        before = Spot(t, t.capture(draw=True), MAGENTA)
        t.need(before.box, "The zoomed terminal shows its marker")
        t.keys("ctrl+d")
        t.wait(lambda: "tab" in t.state()["moving"], "The last pane leaves in a tab transition")
        for i in range(4):
            mark = Spot(t, t.capture(draw=True), MAGENTA)
            t.need(mark.box, "The departing terminal is still visible")
            t.check(.8 < mark.width / before.width < 1.3 and math.dist((mark.x, mark.y), (before.x, before.y)) < 120,
                    f"Frame {i} keeps the marker continuous ({mark.width / before.width:.2f}x, {math.dist((mark.x, mark.y), (before.x, before.y)):.1f} points)")
            before = mark
    t.wait(lambda: t.state()["pane"] == source and len(t.order()) == 1, "The original tab returns")
    t.check(abs(t.settle(20)["view"]["scale"] - 1) < .001, "The original tab keeps its own zoom")
