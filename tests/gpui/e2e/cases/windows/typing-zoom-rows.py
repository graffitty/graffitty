"""Terminal rows move together while typing zooms the camera on Windows, where
letters are drawn without a terminal picture of their own."""
from pathlib import Path
import statistics
import sys
import time

sys.path.append(str(Path(__file__).parents[1] / "flat-world"))
from _rows import bends, centres
from _windows import server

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
preset = "none"
[effects.terminal.typing_pane_zoom]
scale = 1.0
''', "server_config": server("pwsh.exe"), "shell": None}
TIMEOUT = 300


def play(t):
    time.sleep(3)
    for world in ("flat-2d", "flat-3d"):
        t.set_world(world)
        for name, text in (("Korean", "'한글' * 12"), ("box lines", "[string][char]0x2500 * 48")):
            t.say(f"{world}, {name}: type, and the view zooms in and back")
            t.type(f"clear; 1..18 | % {{ {text} }}; \"$([char]27)[?25l\"", enter=True)
            time.sleep(1)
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
            t.need(len(shakes) >= 8, f"Enough moving frames to judge ({len(shakes)} of {len(frames)})")
            shake = statistics.median(shakes)
            print(f"SHAKE {world} {name} {shake:.3f}")
            t.check(shake < .35, f"{name} rows keep their spacing from frame to frame ({shake:.2f} device pixels)")
            t.type("\x03")
