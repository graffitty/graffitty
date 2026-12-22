"""Unit checks only: never launch an app, a server or a native window."""
from pathlib import Path
import sys
import unittest
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tests/gpui"))
import frame_bench as bench  # noqa: E402

VSYNC = 1 / 60


def trace(taken, shown):
    """`measure()`'s output for drawables taken at `taken` and shown at `shown` (0: dropped)."""
    return dict(frames=list(taken), presented=sorted({p for p in shown if p > 0}),
                dropped=sorted(t for t, p in zip(taken, shown) if p <= 0))


def steady(count, latency=3 * VSYNC, start=10.):
    taken = [start + i * VSYNC for i in range(count)]
    return taken, [t + latency for t in taken]


class ZoomMetricsTest(unittest.TestCase):
    def test_dropped_warm_up_drawables_are_latency_not_a_stall(self):
        # Metal's first three drawables never reach the display (present-m1).
        taken, shown = steady(180)
        shown[:3] = [0, 0, 0]
        row = bench.zoom_metrics(trace(taken, shown))
        self.assertAlmostEqual(row["first_present_ms"], 100, delta=.1)
        self.assertAlmostEqual(row["presented_interval_max_ms"], 16.67, delta=.01)
        self.assertEqual(row["dropped"], 3)

    def test_a_stale_frame_is_the_interval_max_not_the_p95(self):
        taken, shown = steady(180)
        # Two drawables dropped mid-run: the display shows one frame for 3 vsyncs.
        shown[90:92] = [0, 0]
        row = bench.zoom_metrics(trace(taken, shown))
        self.assertAlmostEqual(row["presented_interval_max_ms"], 50, delta=.1)
        self.assertAlmostEqual(row["presented_interval_p95_ms"], 16.67, delta=.01)
        self.assertEqual(row["dropped"], 2)
        self.assertAlmostEqual(row["first_present_ms"], 50, delta=.1)

    def test_late_presentation_with_on_time_drawables(self):
        # wgpu: drawables keep their cadence; one frame reaches the display late.
        taken, shown = steady(180)
        shown[60:] = [p + 2 * VSYNC for p in shown[60:]]
        row = bench.zoom_metrics(trace(taken, shown))
        self.assertAlmostEqual(row["interval_max_ms"], 16.67, delta=.01)
        self.assertAlmostEqual(row["presented_interval_max_ms"], 50, delta=.1)
        self.assertEqual(row["dropped"], 0)

    def test_quiet_tail_is_reported_on_its_own(self):
        taken, shown = steady(60)  # The motion stops after one second.
        row = bench.zoom_metrics(trace(taken, shown))
        self.assertAlmostEqual(row["tail_ms"], 3000 - 50 - 59 * 1000 / 60, delta=.1)
        self.assertAlmostEqual(row["presented_interval_max_ms"], 16.67, delta=.01)
        self.assertAlmostEqual(row["presented_fps"], 20, delta=.1)

    def test_only_the_three_second_window_counts(self):
        taken, shown = steady(400)
        shown[300:302] = [0, 0]  # After the window: not counted.
        row = bench.zoom_metrics(trace(taken, shown))
        self.assertEqual(row["dropped"], 0)
        self.assertAlmostEqual(row["fps"], 60, delta=.4)

    def test_no_presentation_timestamps_gives_null_display_metrics(self):
        taken, _ = steady(180)
        row = bench.zoom_metrics(trace(taken, [0] * len(taken)))
        display = ("presented_fps", "presented_interval_p95_ms", "presented_interval_max_ms",
                   "first_present_ms", "tail_ms", "dropped")
        self.assertTrue(all(row[key] is None for key in display), row)
        self.assertAlmostEqual(row["interval_p95_ms"], 16.67, delta=.01)

    def test_one_frame_has_no_interval(self):
        row = bench.zoom_metrics(trace([10.], [10.05]))
        self.assertIsNone(row["interval_max_ms"])
        self.assertIsNone(row["presented_interval_max_ms"])
        self.assertAlmostEqual(row["first_present_ms"], 50, delta=.1)


if __name__ == "__main__":
    unittest.main()
