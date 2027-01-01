"""Close a terminal while a rule ends typing effects in the next pane's app."""
from _camera import Flight

SETUP = {"client": '''[effects.camera]
zoom_mode = "adaptive"
[[rules]]
event = "app_changed"
app = ["cat"]
action = "SettleEffects"
include = ["typing"]
'''}


def play(t):
    t.set_world("flat-2d")
    stays = t.state()["pane"]
    t.gft("pane", "list")  # Needs a shell, before cat takes this one.
    t.settle(20)
    closes = t.split(stays)
    t.type_into(stays, "cat\n")
    t.settle(20)
    t.set_physics(False)
    t.set_tiling(False)
    t.place(stays, -460, 150, 400, 300)
    t.place(closes, 640, 150, 400, 300)
    t.settle(20)
    t.click(t.find(f"pane-{closes}"))
    t.settle(20)
    t.pinch(.8 / t.state()["view"]["scale"])
    base = t.settle(20)["view"]["scale"]

    t.say("Type until the view zooms in, then close the terminal")
    t.type_into(closes, "echo ready-$((2+2))\n")
    t.wait(lambda: t.state()["view"]["scale"] > base + .5, "Typing zooms in", 20)
    # Slowed, so the pan to the next pane has enough painted frames under load.
    with t.slow_motion(3):
        flight = Flight(t, lambda: t.keys("ctrl+d"), seconds=20)
    frames = [flight.start] + [f for _, f in flight.frames if f["frames"] != flight.start["frames"]]
    closed = next((i for i, f in enumerate(frames) if f["pane"] == stays), None)
    t.need(closed, "The other terminal receives focus")
    scales = [f["view"]["scale"] for f in frames]
    zoomed = scales[closed - 1] - base
    t.need(zoomed > .4, f"The view is zoomed in when the terminal closes ({scales[closed - 1]:.2f}, from {base:.2f})")
    # A cut covers the whole way in the frame that closes the terminal.
    between = [s for s in scales[closed:] if base + zoomed * .1 < s < base + zoomed * .9]
    t.check(scales[closed] > base + zoomed * .5, f"The camera does not jump when the terminal closes ({scales[closed - 1]:.2f} to {scales[closed]:.2f})")
    t.check(len(between) >= 3, f"It zooms out over several frames ({len(between)})")
    t.check(max(scales[closed:]) < scales[closed - 1] + .05, "The rule ends the typing zoom, so it only zooms out")
    end = t.settle(20)["view"]["scale"]
    t.check(abs(end - base) < .01, f"It lands on the zoom from before typing ({end:.2f})")
