"""Check translucent pane colour across the last flight and first live frames.

Use world_flight_probe.py's release build, dependencies and private world folder.
An opaque terminal fill hides compositing errors, so leave the pane background
visible behind cyan text. Use --deep-zoom to leave a 25% view for Main View. Keep all captures outside the checkout.
"""
import argparse
import json
import os
from pathlib import Path

import numpy as np

import world_flight_probe as flight

TEXT = r"""stty -echo; tput civis; clear; printf '\033[38;2;0;255;255m'; i=0; while [ $i -lt 8 ]; do printf 'Test ABC abc 0123456\n'; i=$((i+1)); done; sleep 100000"""


def check_cameras(frames, first_live):
    """The scenery eases out of deep zoom. The terminal destination must stay put."""
    # Before binding, the world still belongs to the departing session.
    flying = [f for f in frames[:first_live] if f["flight_t"] is not None and f["flying"]]
    if any(f["destination"] is None for f in flying):
        raise ValueError("Missing destination on a bound frame")
    if len(flying) < 3:
        raise ValueError("Missing camera samples from the session flight")
    live = frames[first_live]["camera"]
    depths = []
    for frame in flying:
        terminal = frame["camera"]
        scenery = frame["scenery_camera"]
        if terminal["frame"]["rotation"] != scenery["frame"]["rotation"]:
            raise AssertionError("The two passes disagree on route orientation")
        depth = scenery["distance"]
        if depth <= 0 or not np.isclose(terminal["distance"], depth, rtol=1e-4):
            raise AssertionError(f"Scenery stopped following the terminal at frame {frame['index']}")
        if not np.allclose(terminal["frame"]["eye"], scenery["frame"]["eye"], atol=1e-4, rtol=1e-6):
            raise AssertionError(f"Camera positions diverged at frame {frame['index']}")
        depths.append(depth)
        target = frame["destination"]
        for key in ("eye", "rect", "rotation"):
            if not np.allclose(target["frame"][key], live["frame"][key], atol=1e-5, rtol=0):
                raise AssertionError(f"Destination {key} drifted at frame {frame['index']}")
        if abs(target["distance"] - live["distance"]) > 1e-5 or target["area"] != live["area"]:
            raise AssertionError(f"Destination plane resized at frame {frame['index']}")
    # Authored views can have different resting depths. Compare the flight
    # with its own endpoints, including the last frame before live drawing.
    start = flying[0]["departure_wall"]["distance"]
    end = live["distance"]
    if not np.isclose(depths[0], start, rtol=0.001) or not np.isclose(depths[-1], end, rtol=0.001):
        raise AssertionError(f"Camera depth jumped at takeoff or landing: {depths[0]}, {depths[-1]}")
    if not any(min(start, end) < depth < max(start, end) for depth in depths) or np.isclose(start, end):
        raise AssertionError("Missing intermediate depth during zoom recovery")
    print(f"Both cameras followed the flight from {start:.3f} to {end:.3f}")


def measure(folder, deep_zoom=False):
    data = json.loads((folder / "world-flight.json").read_text())
    frames = data["frames"]
    i = next((i for i, frame in enumerate(frames) if frame["stage"].startswith("Live")), None)
    if data["clock"] != "simulated 60 Hz" or not i or frames[i - 1]["stage"] != "Fly" or len(frames) < i + 4:
        raise ValueError("Need the final simulated flight frame and four live frames")
    if deep_zoom:
        check_cameras(frames, i)
    x, y, w, h = map(int, frames[i]["live_panes"][0])

    def crop(frame):
        image = flight.image(folder, frame["image"])
        return image[y + h // 5:y + h - h // 12, x + w // 20:x + w - w // 20].astype(np.int16)

    ref = crop(frames[i + 3])
    dark = ref.max(axis=2) < 140
    ink = flight.chroma(ref, flight.CYAN) > 100
    if not dark.size or dark.mean() < 0.25 or ink.mean() < 0.01:
        raise ValueError("Missing terminal background or cyan text")
    # Allow sparse glyph and weather movement. A colour-space switch shifts
    # broad areas even where the terminal and the camera have come to rest.
    result = {}
    for frame in frames[i - 1:i + 3]:
        pixels = crop(frame)
        # A lost scatter pass leaves the backing intact. Verify the glyphs
        # against the settled text independently of the background mask.
        visible = float((flight.chroma(pixels, flight.CYAN)[ink] > 50).mean())
        if visible < 0.95:
            raise ValueError(f"{frame['image']} retains only {visible:.2%} of the settled cyan text")
        change = np.abs(pixels - ref).max(axis=2)
        result[frame["image"]] = float((change[dark] > 15).mean())
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--plugin", type=flight.world_folder)
    flight.add_world_options(parser)
    parser.add_argument("--gpui", type=Path, default=flight.checks.ROOT / "target/release/graffitty-gpui")
    parser.add_argument("--evidence", type=Path, required=True)
    parser.add_argument("--deep-zoom", action="store_true")
    parser.add_argument("--verify-only", action="store_true")
    args = parser.parse_args()
    folder = args.evidence.resolve()
    if folder.is_relative_to(flight.checks.ROOT):
        parser.error("Choose a private evidence directory outside the checkout")
    if not args.verify_only:
        if args.plugin is None:
            parser.error("--plugin is required for capture")
        os.environ.setdefault("GRAFFITTY_TEST_SERVER", str(flight.checks.ROOT / "target/release/gft"))
        before = flight.checks.live_layout_hash()
        try:
            flight.run(args.gpui.resolve(), args.plugin, folder, "simulated",
                       commands=(flight.fill(flight.MAGENTA), TEXT), departure_zoom=0.25 if args.deep_zoom else None,
                       scale=args.render_scale, weather=not args.no_weather)
        finally:
            if flight.checks.live_layout_hash() != before:
                raise RuntimeError("Live workspace layout changed during capture")
    try:
        result = measure(folder, args.deep_zoom)
    except (ValueError, KeyError, OSError, IndexError) as error:
        parser.error(str(error))
    print(json.dumps({"changed_fraction": result}))
    return int(max(result.values()) > 0.02)


if __name__ == "__main__":
    raise SystemExit(main())
