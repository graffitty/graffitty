"""Where terminal rows are in a picture, for the cases that watch them move.
Everything is in linear light, as the eye adds it up."""
import statistics
import time

LINEAR = [n / 255 / 12.92 if n < 11 else ((n / 255 + .055) / 1.055) ** 2.4 for n in range(256)]


def found(picture):
    """Each text row's vertical centre, in device pixels, and its light."""
    band = picture.crop((int(picture.width * .30), 0, int(picture.width * .38), picture.height))
    width, data = band.width, band.tobytes()
    lines = [sum(LINEAR[n] for n in data[y * width:(y + 1) * width]) / width for y in range(band.height)]
    ground = statistics.median(lines)
    rows, row = [], []
    for y, light in enumerate([*lines, 0]):
        if light > ground + .002:
            row.append((y + .5, light - ground))
        elif row:
            ink = sum(n for _, n in row)
            rows.append((sum(y * n for y, n in row) / ink, ink))
            row = []
    usual = statistics.median(ink for _, ink in rows) if rows else 0
    return [(y, ink) for y, ink in rows if .6 * usual < ink < 1.6 * usual]


def centres(picture):
    return [y for y, _ in found(picture)]


def lights(picture):
    return [ink for _, ink in found(picture)]


def bends(rows):
    """How far each row is from halfway between its neighbours."""
    return [b - (a + c) / 2 for a, b, c in zip(rows, rows[1:], rows[2:])]


def tilt(t, fill):
    """Type in the default 3D world: rows tilt with the page and nothing else.
    `fill(text)` shows 18 rows of it and hides the cursor."""
    t.set_world("flat-3d")
    for name, text in (("Korean", "한글"), ("box lines", "────")):
        t.say(f"{name}: type in Main View, and the view tilts and comes back")
        fill(text * 12)
        time.sleep(1)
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
        t.type("\x03")
