"""Unit checks only: never launch an app, a server or a native window."""
from pathlib import Path
import sys
import tempfile
import unittest
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tests/gpui"))
import marked_zoom as check  # noqa: E402


def run(idle=0., marked=0., control=.2, delivered=True, shell_clean=True):
    return dict(idle=idle, marked=marked, control=control, delivered=delivered, shell_clean=shell_clean)


class JudgeTest(unittest.TestCase):
    def test_zoom_needs_more_motion_with_pane_zoom_than_without(self):
        self.assertEqual(check.judge(run(marked=.2), run(marked=.02, control=.02)), "zoom")
        self.assertEqual(check.judge(run(marked=.03), run(marked=.02, control=.02)), "no-zoom",
                         "camera motion alone is not a pane zoom")

    def test_unjudgeable_runs_are_invalid_not_failures(self):
        off = run(marked=.02, control=.02)
        cases = {
            "first responder": (run(marked=.2, delivered=False), off),
            "idle frames": (run(marked=.2, idle=.01), off),
            "reached the shell": (run(marked=.2), run(control=.02, shell_clean=False)),
            "committed-key control changed only": (run(marked=.2, control=.01), off),
            "did not change the committed-key": (run(marked=.2), run(control=.2)),
        }
        for reason, (on, off_run) in cases.items():
            verdict = check.judge(on, off_run)
            self.assertTrue(verdict.startswith("invalid") and reason in verdict, (reason, verdict))


class FractionTest(unittest.TestCase):
    def test_counts_only_pixels_past_the_threshold(self):
        try:
            from PIL import Image
        except ImportError:
            self.skipTest("Pillow is not installed")
        with tempfile.TemporaryDirectory() as folder:
            a, b, c = (Path(folder) / name for name in ("a.png", "b.png", "c.png"))
            Image.new("RGB", (10, 10), (0, 0, 0)).save(a)
            moved = Image.new("RGB", (10, 10), (0, 0, 0))
            for x in range(10):
                moved.putpixel((x, 0), (255, 0, 0))
                moved.putpixel((x, 1), (check.THRESHOLD, 0, 0))
            moved.save(b)
            Image.new("RGB", (5, 5)).save(c)
            self.assertAlmostEqual(check.changed_fraction(a, b), .1)
            self.assertEqual(check.changed_fraction(a, c), 1., "a resized frame counts as all changed")


if __name__ == "__main__":
    unittest.main()
