"""Check landing samples against the same clock used in flight."""
import unittest

from fit_hitch_probe import SlideClock, judge_clock


def landing(end_ms):
    rows = [
        dict(frame=i, ms=ms, fit=dict(began_ms=0., ticks_ms=[ms], seconds=i * .04, held=False))
        for i, ms in enumerate((0., 44.2, 91.2, 203.7, 249.5, 291.1))
    ]
    rows.append(dict(frame=6, ms=end_ms, projection=[1., 0., 0.], main_fit=[1., 0., 0.]))
    return judge_clock(rows, .3)


class FitClockTests(unittest.TestCase):
    def test_catch_up_can_finish_the_fit(self):
        problem, metrics = landing(437.)
        self.assertIsNone(problem)
        self.assertAlmostEqual(metrics["final_step_ms"], 100.)

    def test_premature_landing_still_fails(self):
        problem, _ = landing(300.)
        self.assertIn("last step covers 100.0 ms", problem["reason"])

    def test_fast_displays_use_the_measured_pace(self):
        clock = SlideClock()
        for i in range(1, 6):
            clock.tick(i / 240.)
        self.assertAlmostEqual(clock.cap(), 2. / 240. / .9)


if __name__ == "__main__":
    unittest.main()
