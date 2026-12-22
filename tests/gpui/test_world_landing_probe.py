"""Exercise the handoff measurement without a GPU or a server."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

import numpy as np
from PIL import Image

from world_landing_probe import check_cameras, measure


class LandingTests(unittest.TestCase):
    def setUp(self):
        root = TemporaryDirectory()
        self.addCleanup(root.cleanup)
        self.folder = Path(root.name)
        self.settled = np.full((100, 120, 3), 36, dtype=np.uint8)
        self.settled[40:50, 30:70] = [0, 255, 255]
        frames = []
        for i, stage in enumerate(("Fly", "Live(0)", "Live(1)", "Live(2)", "Live(3)")):
            name = f"{i}.png"
            frames.append(dict(stage=stage, image=name, live_panes=[[0, 0, 120, 100]]))
            Image.fromarray(self.settled).save(self.folder / name)
        (self.folder / "world-flight.json").write_text(
            json.dumps(dict(clock="simulated 60 Hz", frames=frames))
        )

    def test_sparse_changes_are_allowed_on_the_last_flying_frame(self):
        self.settled[40, 30:40] = 36
        Image.fromarray(self.settled).save(self.folder / "0.png")
        self.assertEqual(max(measure(self.folder).values()), 0)

    def test_intact_background_cannot_hide_lost_text_at_handoff(self):
        self.settled[40:50, 30:70] = 36
        for name in ("0.png", "1.png", "2.png", "3.png"):
            with self.subTest(name=name):
                Image.fromarray(self.settled).save(self.folder / name)
                with self.assertRaisesRegex(ValueError, "0.00% of the settled cyan text"):
                    measure(self.folder)
                (self.folder / name).write_bytes((self.folder / "4.png").read_bytes())

    def test_intact_text_cannot_hide_a_background_flash(self):
        self.settled[60:80] = 160
        Image.fromarray(self.settled).save(self.folder / "1.png")
        self.assertGreater(measure(self.folder)["1.png"], 0.02)


class CameraTests(unittest.TestCase):
    @staticmethod
    def camera(depth):
        return dict(frame=dict(eye=[0, 0, depth], rect=[0, 0, 1, 1], rotation=[0, 0, 0, 1]),
                    distance=depth, area=[0, 0, 120, 100])

    def setUp(self):
        self.frames = [
            dict(index=i, flight_t=i / 2, flying=True, camera=self.camera(d),
                 scenery_camera=self.camera(d), destination=self.camera(4),
                 departure_wall=self.camera(10))
            for i, d in enumerate((10, 7, 4))
        ] + [dict(camera=self.camera(4))]

    def test_matching_depths_follow_the_route(self):
        check_cameras(self.frames, 3)

    def test_a_clamped_scenery_camera_fails(self):
        self.frames[0]["scenery_camera"] = self.camera(6)
        with self.assertRaisesRegex(AssertionError, "stopped following"):
            check_cameras(self.frames, 3)

    def test_a_jump_straight_to_the_destination_fails(self):
        self.frames[1].update(camera=self.camera(4), scenery_camera=self.camera(4))
        with self.assertRaisesRegex(AssertionError, "intermediate depth"):
            check_cameras(self.frames, 3)
