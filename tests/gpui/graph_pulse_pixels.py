#!/usr/bin/env python3
"""Pixel check for the terminal-bench graph pulse capture (`GRAFFITTY_TEST_GRAPH_PULSE`).

Reads `<folder>/pulse.json`, `pulse-base.png` and one `pulse-<age>s.png` per
age (frontends/gpui/src/terminal_bench/workspace/graph_pulse.rs). It passes
when:
- every capture painted at its own age, and the ages increase;
- each capture differs from the base inside its recorded mark boxes, with a
  visible change in the head box;
- most changed pixels fall inside those boxes (nothing else moved);
- the head and the changed area move between consecutive ages.

There are no colour assumptions: only differences from the base count.

Run by `graph_tab_push_bench.py --graph-pulse`, or on an evidence folder:
    uv run --no-project --with pillow python tests/gpui/graph_pulse_pixels.py <evidence>/pulse
Self-test (no app or GPU): python3 tests/gpui/graph_pulse_pixels.py --self-test
"""
import json
import math
from pathlib import Path
import sys

from PIL import Image, ImageChops, ImageDraw

# A channel change at least this large counts as painted (8-bit).
CHANGE = 24
# Changed pixels the head box needs, at 1 pixel per point (scaled by area).
HEAD_PIXELS = 4
# Share of all changed pixels that must lie inside the mark boxes.
INSIDE = 0.75
# Box padding in points, for antialiased edges.
PAD = 2.0
# Smallest head or centroid travel between consecutive ages, in pixels.
MOTION = 2.0


class PulseError(AssertionError):
    """The capture does not show a visible, moving pulse where it says."""


def changed_mask(base, image):
    """1-bit-like 'L' mask: 255 where any channel changed by `CHANGE` or more."""
    if base.size != image.size:
        raise PulseError(f"image size {image.size} differs from the base {base.size}")
    r, g, b = ImageChops.difference(base.convert("RGB"), image.convert("RGB")).split()
    largest = ImageChops.lighter(ImageChops.lighter(r, g), b)
    return largest.point(lambda v: 255 if v >= CHANGE else 0)


def count(mask, box=None):
    region = mask.crop(box) if box else mask
    return region.histogram()[255]


def pixel_box(mark, scale, size):
    """The mark's box in image pixels, padded and clipped to the image."""
    x, y = mark["pixel"]
    reach = (mark["radius"] + PAD) * scale
    left, top = max(0, math.floor(x - reach)), max(0, math.floor(y - reach))
    right, bottom = min(size[0], math.ceil(x + reach) + 1), min(size[1], math.ceil(y + reach) + 1)
    if left >= right or top >= bottom:
        raise PulseError(f"mark at {mark['pixel']} is outside the {size[0]}x{size[1]} image")
    return left, top, right, bottom


def centroid(mask, box):
    """Mean position of changed pixels within `box`, or None."""
    left, top, right, bottom = box
    region = mask.crop(box)
    width = right - left
    total = sx = sy = 0
    for index, value in enumerate(region.getdata()):
        if value:
            total += 1
            sx += index % width
            sy += index // width
    return (left + sx / total, top + sy / total) if total else None


def union(boxes):
    return (min(b[0] for b in boxes), min(b[1] for b in boxes), max(b[2] for b in boxes), max(b[3] for b in boxes))


def check_capture(base, image, capture):
    """One age's evidence: changes inside its boxes, a visible head, little else."""
    scale = capture["pixels_per_point"]
    marks = capture["marks"]
    if not marks:
        raise PulseError(f"{capture['image']}: no pulse mark recorded")
    mask = changed_mask(base, image)
    boxes = [pixel_box(mark, scale, image.size) for mark in marks]
    head = count(mask, boxes[0])
    needed = max(1, round(HEAD_PIXELS * scale * scale))
    if head < needed:
        raise PulseError(f"{capture['image']}: head box {boxes[0]} has {head} changed pixels, needs {needed}")
    inside_mask = Image.new("L", image.size, 0)
    draw = ImageDraw.Draw(inside_mask)
    for left, top, right, bottom in boxes:
        draw.rectangle((left, top, right - 1, bottom - 1), fill=255)
    inside = count(ImageChops.multiply(mask, inside_mask))
    total = count(mask)
    if total == 0 or inside / total < INSIDE:
        raise PulseError(f"{capture['image']}: {inside} of {total} changed pixels are inside the pulse boxes")
    area = union(boxes)
    return {
        "image": capture["image"], "age": capture["age"], "head": marks[0]["pixel"],
        "head_changed": head, "inside": inside, "changed": total,
        "centroid": centroid(mask, area),
    }


STATUSES = {"sent": "sent to receiver", "codex": "delivered to Codex", "received": "received in conversation"}


def check_pulse(folder, expected_status=None):
    folder = Path(folder)
    report = json.loads((folder / "pulse.json").read_text())
    delivery = report.get("delivery") or {}
    status = delivery.get("status")
    if (delivery.get("via") != "Desktop::observe_graph" or status not in STATUSES.values()
            or (expected_status is not None and status != expected_status)
            or delivery.get("confirmed") is not (status == STATUSES["received"])):
        raise PulseError(f"unexpected delivery evidence: {delivery}")
    captures = report["captures"]
    if len(captures) < 2:
        raise PulseError(f"needs at least two ages to show motion, got {len(captures)}")
    ages = [c["age"] for c in captures]
    if ages != sorted(ages) or len(set(ages)) != len(ages):
        raise PulseError(f"ages must increase: {ages}")
    for c in captures:
        if not math.isclose(c["painted_age"], c["age"], abs_tol=1e-4):
            raise PulseError(f"{c['image']}: painted at {c['painted_age']}s, not {c['age']}s")
    with Image.open(folder / report["base"]) as raw:
        base = raw.convert("RGB")
    results = []
    for capture in captures:
        with Image.open(folder / capture["image"]) as raw:
            results.append(check_capture(base, raw.convert("RGB"), capture))
    for before, after in zip(results, results[1:]):
        moved = math.dist(before["head"], after["head"])
        if moved < MOTION:
            raise PulseError(f"head moved {moved:.1f}px from {before['image']} to {after['image']}")
        if before["centroid"] is None or after["centroid"] is None:
            raise PulseError(f"no changed pixels to follow from {before['image']} to {after['image']}")
        shift = math.dist(before["centroid"], after["centroid"])
        if shift < MOTION:
            raise PulseError(f"painted pulse moved {shift:.1f}px from {before['image']} to {after['image']}")
    (folder / "pulse-pixels.json").write_text(json.dumps(results, indent=2))
    return results


def self_test():
    import tempfile
    import unittest

    def scene(folder, heads, *, extra=None, scale=2.0, painted=None):
        """A dark base with one wire and a bright dot at each age's head (points)."""
        size = (200, 120)

        def frame(head=None):
            image = Image.new("RGB", size, (30, 32, 38))
            draw = ImageDraw.Draw(image)
            draw.line((20, 60, 180, 60), fill=(120, 200, 170), width=3)
            if head:
                x, y = head[0] * scale, head[1] * scale
                draw.ellipse((x - 5, y - 5, x + 5, y + 5), fill=(160, 230, 200))
            if extra and head:
                draw.rectangle(extra, fill=(250, 250, 250))
            return image

        frame().save(folder / "pulse-base.png")
        captures = []
        for i, head in enumerate(heads):
            age = round(0.3 * (i + 1), 1)
            name = f"pulse-{age}s.png"
            frame(head).save(folder / name)
            captures.append({
                "age": age, "painted_age": painted[i] if painted else age, "image": name,
                "pixels_per_point": scale,
                "marks": [{"pixel": [head[0] * scale, head[1] * scale], "radius": 5}],
            })
        (folder / "pulse.json").write_text(json.dumps({
            "base": "pulse-base.png", "captures": captures,
            "delivery": {"via": "Desktop::observe_graph", "status": STATUSES["sent"], "confirmed": False},
        }))

    class PulsePixelTests(unittest.TestCase):
        def setUp(self):
            temporary = tempfile.TemporaryDirectory()
            self.addCleanup(temporary.cleanup)
            self.folder = Path(temporary.name)

        def test_a_generic_delivery_cannot_prove_codex_delivery(self):
            scene(self.folder, [(30, 30), (50, 30)])
            with self.assertRaisesRegex(PulseError, "delivery"):
                check_pulse(self.folder, expected_status=STATUSES["codex"])

        def test_a_dot_moving_along_its_wire_passes(self):
            scene(self.folder, [(30, 30), (50, 30), (70, 30)])
            results = check_pulse(self.folder)
            self.assertEqual([r["age"] for r in results], [0.3, 0.6, 0.9])
            self.assertTrue(all(r["inside"] == r["changed"] for r in results))
            self.assertTrue((self.folder / "pulse-pixels.json").is_file())

        def test_a_pulse_that_does_not_move_fails(self):
            scene(self.folder, [(40, 30), (40, 30), (40, 30)])
            with self.assertRaisesRegex(PulseError, "head moved"):
                check_pulse(self.folder)

        def test_a_mark_with_nothing_painted_there_fails(self):
            scene(self.folder, [(30, 30), (50, 30)])
            data = json.loads((self.folder / "pulse.json").read_text())
            data["captures"][1]["marks"][0]["pixel"] = [180, 100]
            (self.folder / "pulse.json").write_text(json.dumps(data))
            with self.assertRaisesRegex(PulseError, "head box"):
                check_pulse(self.folder)

        def test_changes_outside_the_boxes_fail(self):
            scene(self.folder, [(30, 30), (50, 30)], extra=(120, 80, 190, 115))
            with self.assertRaisesRegex(PulseError, "inside the pulse boxes"):
                check_pulse(self.folder)

        def test_a_capture_painted_at_another_age_fails(self):
            scene(self.folder, [(30, 30), (50, 30)], painted=[0.3, 0.7])
            with self.assertRaisesRegex(PulseError, "painted at 0.7s"):
                check_pulse(self.folder)

        def test_one_age_cannot_show_motion(self):
            scene(self.folder, [(30, 30)])
            with self.assertRaisesRegex(PulseError, "at least two ages"):
                check_pulse(self.folder)

        def test_colour_is_not_assumed(self):
            # Any visible change works: a darker head than the background.
            scene(self.folder, [(30, 30), (50, 30)])
            for name in ("pulse-0.3s.png", "pulse-0.6s.png"):
                with Image.open(self.folder / name) as raw:
                    image = raw.convert("RGB")
                with Image.open(self.folder / "pulse-base.png") as raw:
                    base = raw.convert("RGB")
                darker = Image.composite(Image.new("RGB", image.size, (0, 0, 0)), base, changed_mask(base, image))
                darker.save(self.folder / name)
            check_pulse(self.folder)

    suite = unittest.defaultTestLoader.loadTestsFromTestCase(PulsePixelTests)
    result = unittest.TextTestRunner(verbosity=2).run(suite)
    raise SystemExit(0 if result.wasSuccessful() else 1)


def main(argv):
    if argv[1:] == ["--self-test"]:
        self_test()
    if len(argv) != 2:
        raise SystemExit(__doc__)
    try:
        results = check_pulse(argv[1])
    except PulseError as error:
        print(f"graph pulse pixels: FAIL {error}", file=sys.stderr)
        raise SystemExit(1) from None
    print(json.dumps(results, indent=2))
    print("graph pulse pixels: PASS")


if __name__ == "__main__":
    main(sys.argv)
