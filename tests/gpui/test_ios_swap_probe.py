import unittest

from ios_swap_probe import judge


class SwapProbe(unittest.TestCase):
    trip = [50] * 4 + [24] * 4 + [50] * 4

    def test_complete_trip(self):
        self.assertIn("12 frames", judge(self.trip, 1))

    def test_single_black_frame_during_slide(self):
        with self.assertRaisesRegex(ValueError, r"first indices \[4\]"):
            judge(self.trip[:4] + [0] + self.trip[4:], 1)

    def test_brief_page_flash_inside_a_hold(self):
        for flash in ([50], [50, 50]):
            levels = [50] * 4 + [24] * 4 + flash + [24] * 4 + [50] * 4
            with self.subTest(flash=flash), self.assertRaisesRegex(ValueError, "workspace flash at frame 8"):
                judge(levels, 1)

    def test_slide_shades_do_not_count_as_a_page_flash(self):
        levels = [50] * 4 + [39, 33, 30] + [24] * 4 + [29, 38] + [50] * 4
        self.assertIn("17 frames", judge(levels, 1))

    def test_insufficient_evidence(self):
        for levels in ([], [50] * 30, self.trip[:-4], [50] * 4 + [24] + [50] * 4):
            with (
                self.subTest(levels=levels),
                self.assertRaisesRegex(ValueError, "cannot judge"),
            ):
                judge(levels, 1)

    def test_a_flash_can_interrupt_the_slide_before_either_page_settles(self):
        for flash in ([52], [52, 54], [18], [16, 18]):
            levels = [50] * 4 + [38, 35] + flash + [31, 29] + [24] * 4 + [50] * 4
            with self.subTest(flash=flash), self.assertRaisesRegex(ValueError, "brightness flash at frame 6"):
                judge(levels, 1)

    def test_minor_reversal_in_a_slide_is_allowed(self):
        levels = [50] * 4 + [38, 36, 38, 31] + [24] * 4 + [50] * 4
        self.assertIn("16 frames", judge(levels, 1))
