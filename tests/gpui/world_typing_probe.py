"""Check the exposed backdrop from rest through the first key and release.

Use world_flight_probe.py's release build and dependencies. Pass --plugin
with the absolute world folder and --evidence with a new directory. Give the
world's --render-scale and, if it moves at another scale, --motion-render-scale.
Repeat with --still-camera to hold the terminal lens through the same key.
Weather is off so snow cannot mask a change in scenery colour.
"""
import argparse
import json
import os
from pathlib import Path

import numpy as np
from PIL import Image

import dock_toggle_probe as dock
import world_flight_probe as flight


def sample_points(rows, size):
    """Keep the same points clear of the docks, pane, title and shadow throughout."""
    x, y = np.meshgrid(np.arange(0, size[0], 4), np.arange(0, size[1], 4))
    clear = np.ones(x.shape, dtype=bool)
    for row in rows:
        area = np.array(row["drawn"]["area"]) * row["device"]
        left, top, w, h = area
        clear &= (x > left + 12) & (x < left + w - 12) & (y > top + 12) & (y < top + h - 12)
        for a, b, width, height in row["drawn"]["panes"].values():
            dx, dy = max(22, .06 * w), max(22, .06 * h)
            clear &= (x < a - dx) | (x > a + width + dx) | (y < b - 48 - dy) | (y > b + height + dy)
    return y[clear], x[clear]


REST = 40
AFTER = 60


def validate_motion(rows, still):
    keys = [i for i, r in enumerate(rows) if r.get("dispatch", {}).get("key") == "z"]
    if keys != [REST] or len(rows) <= REST + AFTER or rows[REST]["dispatch"]["propagate"]:
        raise ValueError("Expected one handled key after 40 resting frames")
    weights = np.array([r["drawn"]["typing_camera"]["weight"] for r in rows])
    if not np.isfinite(weights).all() or np.any(weights[:REST] > .01) or np.any(weights[-AFTER:] > .01):
        raise ValueError("Expected the camera at rest before and after typing")
    if max(weights[REST:-AFTER]) <= .5:
        raise ValueError("Key did not start typing")
    if any(r["drawn"].get("typing_clock") != "idle" for r in rows[-AFTER:]):
        raise ValueError("Expected 60 idle draws after release")
    # Main View magnifies the terminal independently of the scenery in world_views.
    lens = [r["drawn"]["typing_camera"] for r in rows]
    transforms = np.array([[c["zoom"], *c["tilt"], *c["offset"]] for c in lens])
    if not np.isfinite(transforms).all() or still != np.allclose(transforms, transforms[0], atol=1e-5, rtol=1e-5):
        raise ValueError("Terminal camera motion does not match the requested mode")
    cameras = [r["scenery_camera"] for r in rows]
    if not all(cameras):
        raise ValueError("Missing scenery camera")
    def pose(camera):
        frame = camera["frame"]
        return [*frame["eye"], *frame["rotation"], *frame["rect"], camera["distance"], *camera["area"]]
    poses = np.array([pose(c) for c in cameras])
    if not np.isfinite(poses).all():
        raise ValueError("Invalid scenery camera")
    if not np.allclose(poses, poses[0], atol=1e-5, rtol=1e-5):
        raise ValueError("Typing moved the scenery camera")


def brightness(luma, still):
    values = np.asarray(luma)
    rest = np.median(values[:REST])
    delta = float(abs(np.median(values[-AFTER:]) - rest))
    deviation = float(np.max(np.abs(values - rest)))
    if delta > .01:
        raise ValueError(f"Backdrop did not return to resting brightness ({delta:.5f})")
    if still and deviation > .015:
        raise ValueError(f"Still-camera brightness deviation {deviation:.5f}")
    return dict(rest_return=delta, largest_deviation=deviation)


def check(folder, still=False):
    capture = json.loads((folder / "dock-toggle.json").read_text())
    rows = [r for r in capture["frames"] if r["phase"] == "typing-control-hide-1"]
    if capture["error"] or len(rows) < 30 or [r["frame"] for r in rows] != list(range(len(rows))):
        raise ValueError(capture["error"] or "Missing typing frames")
    expected = Path(json.loads((folder / "launch.json").read_text())["world"]).name
    if any(r.get("world") != expected or not r.get("scenery_ready") for r in rows):
        raise ValueError("Expected the selected world fully painted throughout the control")
    validate_motion(rows, still)
    with Image.open(folder / rows[0]["image"]) as first:
        size = first.size
    y, x = sample_points(rows, size)
    if len(x) < 150:
        raise ValueError("Too little exposed scenery")
    colors = []
    for row in rows:
        with Image.open(folder / row["image"]) as image:
            if image.size != size:
                raise ValueError("Window resized during the control")
            colors.append(np.asarray(image.convert("RGB"))[y, x])
    result = measure(np.asarray(colors, dtype=float), key=REST)
    result.update(brightness(result["median_luma"], still), still_camera=still)
    return result


def measure(colors, key=1):
    if np.ptp(colors[0].mean(axis=1)) < 10:
        raise ValueError("Backdrop has no visible detail")
    # Check individual channels as well as luma to catch equal-brightness tint changes.
    means = colors.mean(axis=1) / 255.
    median = np.median(colors @ [.2126, .7152, .0722], axis=1) / 255.
    steps = np.abs(np.diff(np.column_stack([means, median]), axis=0))
    return dict(frames=len(colors), samples=colors.shape[1], largest_step=float(steps.max()),
                first_key=float(steps[key - 1].max()), median_luma=median.tolist(), mean_rgb=means.tolist())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--plugin", required=True, type=flight.world_folder)
    parser.add_argument("--gpui", required=True, type=Path)
    parser.add_argument("--evidence", type=Path, required=True)
    parser.add_argument("--render-scale", type=flight.render_scale, default=1.0)
    parser.add_argument("--motion-render-scale", type=flight.render_scale)
    parser.add_argument("--still-camera", action="store_true", help="hold zoom, tilt, drift, shake and pane zoom")
    args = parser.parse_args()
    binary, folder = args.gpui.resolve(), args.evidence.resolve()
    os.environ.setdefault("GRAFFITTY_TEST_SERVER", str(binary.with_name("gft")))
    config = flight.client_config(args.plugin.name, args.render_scale,
                                  motion_scale=args.motion_render_scale, weather=False)
    if args.still_camera:
        # Covering a curved sheet changes the lens even with camera.zoom off.
        config += '[effects]\ndisabled=["camera.zoom","camera.tilt","camera.drift","camera.shake","pane_zoom","sheet.curvature"]\n'
    dock.run(binary, folder, str(args.plugin), backdrop=None, typing=True, typing_step=True,
             typing_nav=True, scenery=config)
    result = check(folder, args.still_camera)
    (folder / "typing-colour.json").write_text(json.dumps(result, indent=2))
    print({k: v for k, v in result.items() if not isinstance(v, list)})
    if result["largest_step"] > .02:
        raise SystemExit("Backdrop changed by more than 2% between frames")


if __name__ == "__main__":
    main()
