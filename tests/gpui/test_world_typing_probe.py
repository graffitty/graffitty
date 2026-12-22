"""Check the typing pixel measurement without a GPU."""
import unittest

import numpy as np

from world_typing_probe import brightness, measure, sample_points, validate_motion


class TypingBackdropTests(unittest.TestCase):
    def test_return_and_still_deviation_are_independent(self):
        values = np.full(180, .45)
        values[60] += .016
        brightness(values, still=False)
        with self.assertRaisesRegex(ValueError, "deviation"):
            brightness(values, still=True)
        values[60] = .45
        values[-60:] += .011
        with self.assertRaisesRegex(ValueError, "return"):
            brightness(values, still=False)

    def test_motion_requires_a_handled_key_and_complete_release(self):
        def frame(weight):
            camera = dict(eye=[0, 0, 0], rotation=[0, 0, 0, 1], rect=[0, 0, 1, 1])
            return dict(drawn=dict(typing_clock="idle" if weight == 0 else "camera",
                                   typing_camera=dict(weight=weight, zoom=1., tilt=[0, 0], offset=[0, 0])),
                        scenery_camera=dict(frame=camera, distance=1, area=[0, 0, 1, 1]))
        rows = [frame(0.) for _ in range(180)]
        with self.assertRaisesRegex(ValueError, "handled key"):
            validate_motion(rows, True)
        rows[40]["dispatch"] = dict(key="z", propagate=False)
        with self.assertRaisesRegex(ValueError, "start typing"):
            validate_motion(rows, True)
        rows[55] = frame(.8)
        validate_motion(rows, True)
        rows[55]["drawn"]["typing_camera"]["zoom"] = 1.3
        validate_motion(rows, False)
        rows[-1]["drawn"]["typing_clock"] = "camera"
        with self.assertRaisesRegex(ValueError, "idle"):
            validate_motion(rows, False)
        rows[-1]["drawn"]["typing_clock"] = "idle"
        with self.assertRaisesRegex(ValueError, "motion"):
            validate_motion(rows, True)
        rows[-1]["scenery_camera"]["frame"]["eye"][0] = .1
        with self.assertRaisesRegex(ValueError, "scenery camera"):
            validate_motion(rows, False)
        rows[-1] = frame(0.)
        rows[-60] = frame(.2)
        with self.assertRaisesRegex(ValueError, "at rest"):
            validate_motion(rows, False)

    def test_points_exclude_the_whole_motion_and_the_docks(self):
        rows = [
            {"device": 2, "drawn": {"area": [40, 20, 230, 230],
                                    "panes": {"t1": [x, 200, 90, 110]}}}
            for x in (140, 310)
        ]
        y, x = sample_points(rows, (600, 600))
        self.assertGreater(len(x), 150)
        self.assertTrue(np.all((x > 92) & (x < 528) & (y > 52) & (y < 488)))
        for left in (140, 310):
            self.assertFalse(np.any((x >= left - 22) & (x <= left + 112) & (y >= 130) & (y <= 332)))

    def test_colour_change_survives_an_unchanged_luma(self):
        colors = np.array([[[20., 30., 40.], [100., 110., 120.]]] * 3)
        colors[1] += [10., -10 * .2126 / .7152, 0.]
        result = measure(colors)
        self.assertAlmostEqual(result["median_luma"][0], result["median_luma"][1])
        self.assertGreater(result["first_key"], .02)
        self.assertAlmostEqual(result["largest_step"], 10 / 255)

    def test_flat_placeholder_is_not_a_passing_world(self):
        with self.assertRaisesRegex(ValueError, "no visible detail"):
            measure(np.zeros((35, 200, 3)))
