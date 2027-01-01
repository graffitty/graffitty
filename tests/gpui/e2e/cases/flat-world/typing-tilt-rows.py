"""Terminal rows keep their place while typing only tilts Main View: the page
stays at its own pixel size, so no row wriggles or pulses by itself."""
import statistics
import time

from _rows import bends, centres, lights

SETUP = {"client": '''[effects.behavior]
idle_after = 0.6
[effects.camera]
zoom = 1.0
zoom_mode = "typing"
dof_blur_amount = 0.0
[effects.lighting]
strength = 0.0
[effects.terminal.typing_particles]
preset = "none"
[effects.terminal.typing_pane_zoom]
scale = 1.0
'''}


def play(t):
    t.set_world("flat-3d")
    for name, text in (("Korean", "한글"), ("box lines", "────")):
        t.say(f"{name}: type in Main View, and the view tilts and comes back")
        t.run(f"clear; for i in $(seq 1 18); do echo '{text * 12}'; done; printf '\\033[?25l'")
        t.settle(20)
        rest = t.capture(draw=True).convert("L")
        frames, glow, scales, typed, begun = [], [], [], 0, time.monotonic()
        while (now := time.monotonic() - begun) < 3:
            if now < 1.8 and now - typed > .13:
                t.type("a")
                typed = now
            picture = t.capture(draw=True).convert("L")
            glow.append(lights(picture)[1:17])
            frames.append(centres(picture)[1:17])
            scales.append(t.state()["wall"]["capture_scale"])
        still = centres(rest)[1:17]
        pairs = [(a, b) for a, b in zip(frames, frames[1:])
                 if len(a) == len(b) == len(still) == 16 and max(abs(p - q) for p, q in zip(a, b)) > .02]
        t.need(len(pairs) >= 8, f"Enough moving frames to judge ({len(pairs)})")
        moved = max(abs(p - q) for a, _ in pairs for p, q in zip(a, still))
        t.check(moved > 1, f"The view tilts: rows move up to {moved:.1f} device pixels")
        t.check(all(abs(s - 1) < 1e-3 for s in scales), f"The page keeps its own pixel size ({min(scales):.3f} to {max(scales):.3f})")
        wriggles = [max(abs(p - q) for p, q in zip(bends(a), bends(b))) for a, b in pairs]
        worst = statistics.quantiles(wriggles, n=10)[8]
        print(f"WRIGGLE {name} median {statistics.median(wriggles):.3f} p90 {worst:.3f}")
        t.check(worst < .08, f"{name} rows keep their spacing from frame to frame ({worst:.3f} device pixels)")
        pulses = [max(abs((q - p) - statistics.median(y - x for x, y in zip(a, b))) for p, q in zip(a, b)) / statistics.median(b)
                  for a, b in zip(glow, glow[1:]) if len(a) == len(b) == 16 and a != b]
        pulse = statistics.median(pulses)
        print(f"PULSE {name} median {pulse:.3f} max {max(pulses):.3f}")
        t.check(pulse < .03, f"No row brightens or dims by itself ({pulse:.1%} of its light)")
        t.run("")
