"""Terminal rows move together while typing zooms the camera: no row shakes
by itself. Korean comes from a system font, box lines from the app."""
import statistics
import time

from _rows import bends, centres

SETUP = {"client": '''[effects.behavior]
idle_after = 0.5
[effects.camera]
zoom = 1.35
zoom_mode = "typing"
tilt_limit_deg = 0.0
drift_px = 0.0
dof_blur_amount = 0.0
[effects.sheet]
ripple = 0.0
typing_shape = "flat"
[effects.lighting]
strength = 0.0
[effects.terminal.typing_particles]
preset = "sparks"
[effects.terminal.typing_pane_zoom]
scale = 1.0
'''}


def play(t):
    for world in ("flat-2d", "flat-3d"):
        t.set_world(world)
        for name, text in (("Korean", "한글"), ("box lines", "────")):
            t.say(f"{world}, {name}: type, and the view zooms in and back")
            t.run(f"clear; for i in $(seq 1 18); do echo '{text * 12}'; done; printf '\\033[?25l'")
            t.settle(20)
            frames, typed, begun = [], 0, time.monotonic()
            while (now := time.monotonic() - begun) < 3.5:
                if now < 1.5 and now - typed > .15:
                    t.type("a")
                    typed = now
                picture = t.capture(draw=True).convert("L")
                frames.append((t.state()["view"]["scale"], bends(centres(picture)[1:17])))
            zooms = [zoom for zoom, _ in frames]
            t.check(max(zooms) - min(zooms) > .2, f"The view zooms ({min(zooms):.2f} to {max(zooms):.2f})")
            shakes = [max(abs(p - q) for p, q in zip(a, b)) for (z, a), (y, b) in zip(frames, frames[1:])
                      if z != y and len(a) == len(b) == 14]
            t.need(len(shakes) >= 10, f"Enough moving frames to judge ({len(shakes)})")
            shake = statistics.median(shakes)
            t.check(shake < .35, f"{name} rows keep their spacing from frame to frame ({shake:.2f} device pixels)")
            t.run("")
