"""Check the film recorder and the graffitty.nvim scenes without an app.

    uv run --with pillow --with websocket-client python tests/gpui/test_video_take.py

The film test runs only where FFmpeg has libsvtav1.
"""
from pathlib import Path
import shutil
import sys
import tempfile
import time
import types
import unittest

ROOT = Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT / "videos/graffitty-nvim/recording"), str(ROOT / "videos/shared")]
import gpui_take  # noqa: E402
import record  # noqa: E402


class Scenes(unittest.TestCase):
    def test_every_typed_phrase_has_a_schedule(self):
        record.verify_typing()

    def test_the_demo_project_is_complete(self):
        fixture = record.HERE / "fixture"
        self.assertIn("for i in {1..10}", (fixture / "some_bash_script.sh").read_text())
        for name, classes in (("cater_task1.py", "14"), ("cater_task2.py", "301")):
            self.assertIn(f"num_classes = {classes}", (fixture / "project/dataset_configs" / name).read_text())


@unittest.skipUnless(shutil.which("ffmpeg") and shutil.which("ffprobe"), "needs FFmpeg")
class Film(unittest.TestCase):
    def test_scenes_are_joined_and_every_frame_is_kept(self):
        """Also with a slow app: late pictures repeat, so the film keeps time."""
        class Link:
            def ask(self, do):
                time.sleep(.08)
                return {"width": 64, "height": 64, "binary": b"\x40\x80\xc0\xff" * 64 * 64}

        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "footage.mp4"
            camera = gpui_take.Camera(types.SimpleNamespace(slow=gpui_take.SLOW, connect=Link, picture_of=lambda link: ((64, 64), link.ask("capture")["binary"])), path)
            camera.start()
            ends = []
            for _ in range(2):
                camera.roll()
                time.sleep(1)
                ends.append(camera.cut())
                time.sleep(.3)  # Not filmed.
            camera.close()
            self.assertIsNone(camera.error)
            second = gpui_take.FPS / gpui_take.SLOW
            for length in (ends[0], ends[1] - ends[0]):
                self.assertAlmostEqual(length, second, delta=4)
            self.assertGreater(camera.repeated, 0)
            _, stream = gpui_take.probe_av1(path)
            self.assertEqual(int(stream["nb_read_frames"]), ends[1])


if __name__ == "__main__":
    unittest.main()
