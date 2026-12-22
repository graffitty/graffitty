"""Unit checks only: never launch an app, a server or a native window."""
from pathlib import Path
import sys
import tempfile
import unittest
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tests/gpui"))
import grouping_check as bench  # noqa: E402

try:
    from PIL import Image
except ImportError:  # The default test runner has no Pillow.
    Image = None


def frame(paint, submit, linear=(0, 0), skipped=0):
    """One frames.json sample with `paint` + `submit` render passes."""
    def counts(passes, linear_passes, skip):
        return dict(passes=passes, linear_passes=linear_passes, linear_runs=linear_passes,
                    skipped=skip, group_us=1.)
    return dict(wgpu_passes_paint=counts(paint, linear[0], 0),
                wgpu_passes_submit=counts(submit, linear[1], skipped))


class PassMediansTest(unittest.TestCase):
    def test_adds_paint_and_submit_passes_per_frame(self):
        frames = [frame(2, 30, (1, 14)), frame(2, 32, (1, 15)), frame(3, 40, (1, 19), skipped=1)]
        medians = bench.pass_medians(frames)
        self.assertEqual(medians["passes"], 34)
        self.assertEqual(medians["linear_passes"], 16)
        self.assertEqual(medians["skipped_frames"], 1)

    def test_a_build_without_counts_is_rejected(self):
        with self.assertRaisesRegex(RuntimeError, "macos-wgpu"):
            bench.pass_medians([dict(draw_ms=1.)])


@unittest.skipIf(Image is None, "needs Pillow, like workspace_bench.py")
class RgbaDifferenceTest(unittest.TestCase):
    def setUp(self):
        self.folder = Path(tempfile.mkdtemp())

    def save(self, name, pixels, size=(4, 3)):
        image = Image.new("RGBA", size, (10, 20, 30, 255))
        for xy, rgba in pixels.items():
            image.putpixel(xy, rgba)
        image.save(self.folder / name)
        return self.folder / name

    def test_identical_bytes_pass(self):
        self.assertIsNone(bench.rgba_difference(self.save("a.png", {}), self.save("b.png", {})))

    def test_one_alpha_step_fails_with_its_box(self):
        a = self.save("a.png", {})
        b = self.save("b.png", {(2, 1): (10, 20, 30, 254)})
        difference = bench.rgba_difference(a, b)
        self.assertEqual(difference["pixels"], 1)
        self.assertEqual(difference["bbox"], (2, 1, 3, 2))
        self.assertEqual(difference["max_channel_delta"], 1)

    def test_a_size_change_fails(self):
        difference = bench.rgba_difference(self.save("a.png", {}), self.save("b.png", {}, (5, 3)))
        self.assertEqual(difference["size"], [(4, 3), (5, 3)])


class GroupingFailuresTest(unittest.TestCase):
    def test_fewer_passes_and_same_pixels_pass(self):
        self.assertEqual(bench.grouping_failures(dict(passes=40), dict(passes=4), {18: None, 50: None}), [])

    def test_equal_passes_fail(self):
        failures = bench.grouping_failures(dict(passes=4), dict(passes=4), {18: None, 50: None})
        self.assertEqual(len(failures), 1)
        self.assertIn("did not drop", failures[0])

    def test_changed_pixels_fail_even_with_fewer_passes(self):
        changed = dict(pixels=3, bbox=(0, 0, 2, 2), max_channel_delta=1, mask=None)
        failures = bench.grouping_failures(dict(passes=40), dict(passes=4), {18: None, 50: changed})
        self.assertEqual(len(failures), 1)
        self.assertTrue(failures[0].startswith("tick 50: pixels=3"))
        self.assertNotIn("mask", failures[0])


if __name__ == "__main__":
    unittest.main()
