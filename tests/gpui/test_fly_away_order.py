"""Check graph retirement against a moving stroke without a GPU."""
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

import numpy as np
from PIL import Image

from fly_away_order import resized_pixels, check_shades, handoff_graph, handoff_ink, handoff_shades, resized_handoff, retired_wire


class ResizedFlightTests(unittest.TestCase):
    def test_output_can_change_but_the_grid_must_be_final(self):
        sample = dict(live=[120, 32], captured=[120, 32], labels=["GRID120x32"] * 2,
                      before=["GRID42x11", "TICK10"], first_tick="TICK15", grace_ms=150, resizes=0,
                      initial=["START42x11"] * 2, alternate=True, ticks=["TICK15", "TICK20"])
        self.assertEqual(resized_handoff(sample), [])
        self.assertEqual(resized_handoff(sample | dict(before=["GRID120x32", "TICK10"], resizes=1)), [])
        for change in (dict(grace_ms=149), dict(resizes=-1), dict(first_tick="TICK12"),
                       dict(before=["GRID42x11", "TICK15"]), dict(initial=["START120x32"] * 2), dict(alternate=False), dict(ticks=["15", "20"]),
                       dict(initial=["START42x32"] * 2), dict(captured=[42, 11]), dict(labels=["GRID42x11", "GRID120x32"]),
                       dict(ticks=["TICK15"] * 2), dict(live=[42, 11], captured=[42, 11], labels=["GRID42x11"] * 2)):
            self.assertTrue(resized_handoff(sample | change))
        self.assertTrue(resized_handoff(None))


    def test_resized_labels_need_both_edges_stable_color_and_a_moving_clock(self):
        image = np.zeros((100, 240, 3), dtype=np.int16)
        image[22:32, 10:30] = image[22:32, -30:-10] = (255, 0, 255)
        image[22:32, -30:-10] = (7, 0, 14)
        image[34:40, 10:20] = (0, 255, 0)
        live = image.copy()
        live[12:18, :30] = 255
        self.assertIn("Painted PTY counter stayed frozen at landing", resized_pixels(image, live)[1])
        live[34:40] = np.roll(live[34:40], 40, axis=1)
        self.assertEqual(resized_pixels(image, live)[1], [])
        dim = live.copy()
        dim[22:32, 10:30] = (88, 0, 88)
        self.assertTrue(resized_pixels(image, dim)[1])
        centered = np.roll(image, 120, axis=1)
        self.assertTrue(resized_pixels(centered, np.roll(live, 120, axis=1))[1])
        live[:, 120:] = np.roll(live[:, 120:], 10, axis=0)
        self.assertTrue(resized_pixels(image, live)[1])
        live[:, 120:] = 0
        self.assertTrue(resized_pixels(live, live)[1])


class GraphHandoffTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.folder = Path(directory.name)
        self.graph = np.zeros((96, 200, 3), dtype=np.int16)
        self.save("hidden", self.graph)
        self.graph[40:43, 65:135] = [226, 117, 65]
        self.graph[37:46, 61:70] = self.graph[37:46, 130:139] = [110, 190, 85]
        for i in range(1, 7):
            self.save(f"live-{i}", self.graph)

    def save(self, name, frame):
        Image.fromarray(frame.astype(np.uint8)).save(self.folder / f"handoff-{name}.png")

    def test_neutral_text_changes_do_not_duplicate_colored_wires(self):
        # One antialiased socket edge shares the prompt's gray.
        self.graph[37, 61] = [141, 141, 144]
        live = self.graph.copy()
        live[10:13, 70:130] = [141, 141, 143]
        self.assertEqual(handoff_graph(self.folder, self.graph, live)[1], [])

    def test_duplicate_ink_fails_in_either_direction(self):
        doubled = self.graph + np.roll(self.graph, 18, axis=0)
        scores, failures = handoff_graph(self.folder, self.graph, doubled)
        self.assertEqual(scores[0], 1.)
        self.assertTrue(any("mask changed on live frame 0" in reason for reason in failures))
        self.save("live-6", doubled)
        _, failures = handoff_graph(self.folder, self.graph, self.graph)
        self.assertTrue(any("mask changed on live frame 0" in reason for reason in failures))

    def test_one_pixel_shift_and_non_graph_changes_are_allowed(self):
        shifted = np.roll(self.graph, 1, axis=0)
        shifted[60:65, 70:125] = [115, 50, 220]
        shifted[60:65, :25] = [226, 117, 65]
        self.assertEqual(handoff_graph(self.folder, self.graph, shifted)[1], [])

    def test_nearby_wire_color_can_cross_a_quantization_boundary(self):
        live = self.graph.copy()
        live[40:43, 70:130] = [226, 117, 63]
        self.assertEqual(handoff_graph(self.folder, self.graph, live)[1], [])

    def test_missing_wires_or_sockets_fail_even_when_every_frame_agrees(self):
        wire = np.zeros_like(self.graph)
        wire[40:43, 70:130] = self.graph[40:43, 70:130]
        for part, frame in [("socket", wire), ("wire", self.graph - wire)]:
            with self.subTest(missing=part):
                for i in range(1, 7):
                    self.save(f"live-{i}", frame)
                _, failures = handoff_graph(self.folder, frame, frame)
                self.assertIn(f"Missing {part} ink on the assembled landing sheet", failures)
                self.assertIn(f"Missing {part} ink on the settled live frame", failures)

    def test_duplicate_wire_fails_separately_from_same_color_sockets(self):
        graph = self.graph.copy()
        graph[40:43, 70:130] = [110, 190, 85]
        for i in range(1, 7):
            self.save(f"live-{i}", graph)
        duplicate = graph.copy()
        duplicate[60:63, 90:96] = [110, 190, 85]
        _, failures = handoff_graph(self.folder, graph, duplicate)
        self.assertTrue(any("wire mask changed on live frame 0" in reason for reason in failures))


class LandingTests(unittest.TestCase):
    def setUp(self):
        self.frame = np.zeros((600, 1000, 3), dtype=np.int16)
        for x in (190, 580):
            self.frame[155:163, x:x+100:3] = 190
            self.frame[175:183, x:x+60:3] = 150

    def test_identical_ink_positions_do_not_hide_a_tint_change(self):
        live = self.frame.copy()
        live[155:169, 190:240] = [180, 100, 50]
        assembled = live.copy()
        assembled[155:169, 190:240] = [180, 50, 100]
        self.assertEqual(handoff_ink(assembled, live)[1], [])
        self.assertIn("left-opaque shade changed at landing", handoff_shades(assembled, live))

    def test_subpixel_rounding_is_tolerated(self):
        self.assertEqual(handoff_ink(self.frame, np.roll(self.frame, 1, axis=0))[1], [])

    def test_changed_right_prompt_with_same_ink_count_fails(self):
        other = self.frame.copy()
        other[:, 500:] = np.roll(other[:, 500:], 9, axis=0)
        for a, b in ((self.frame, other), (other, self.frame)):
            _, failures = handoff_ink(a, b)
            self.assertEqual(len(failures), 1)
            self.assertIn("right", failures[0])

    def test_two_blank_frames_cannot_pass(self):
        self.assertEqual(len(handoff_ink(self.frame * 0, self.frame * 0)[1]), 2)



class RetiredWireTests(unittest.TestCase):
    def setUp(self):
        self.delta = {t: np.zeros((32, 32), dtype=np.int16) for t in (0, 50, 250, 400)}
        self.delta[0][:, 10:12] = 100
        self.delta[50][:, 11:13] = 115
        self.delta[250][:, 8:10] = 40

    def test_a_moving_wire_can_brighten(self):
        self.assertEqual(retired_wire(self.delta)[1], [])

    def test_a_wider_dimmer_wire_fails(self):
        self.delta[50][:, 11:15] = 90
        self.assertTrue(retired_wire(self.delta)[1])

    def test_a_stray_wire_outside_the_original_position_fails(self):
        self.delta[400][:, 20] = 8
        self.assertTrue(retired_wire(self.delta)[1])


class ShadeTests(unittest.TestCase):
    def setUp(self):
        self.runs = {name: {
            f"{side}-{run}": np.full((10, 10, 4), (*rgb, 255), dtype=np.int16)
            for side in ("left", "right")
            for run, rgb in (("opaque", (76, 69, 78)), ("translucent", (141, 141, 143)), ("dim", (90, 56, 61)))
        } for name in ("live", "departure", "cached", "first-motion")}

    def test_one_dim_row_can_fail_on_just_the_first_moving_frame(self):
        self.assertFalse(check_shades(self.runs, False)[1])
        self.runs["first-motion"]["right-dim"][:4] = 0
        self.assertIn("right-dim", check_shades(self.runs, False)[1][0])

    def test_unchanged_blank_frames_do_not_pass_the_lens_check(self):
        for frame in self.runs.values():
            for run in frame.values():
                run[:] = 0
        self.assertEqual(len(check_shades(self.runs, True)[1]), 6)
