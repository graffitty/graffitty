"""The parts of the store screenshot tools that need no device."""
from pathlib import Path
import sys
import tomllib
import unittest

try:
    from PIL import Image
except ImportError:
    Image = None

FOLDER = Path(__file__).resolve().parents[2] / "tools/store_screenshots"


@unittest.skipUnless(Image, "Pillow is not installed")
class StoreScreenshots(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        sys.path.insert(0, str(FOLDER))
        cls.addClassCleanup(sys.path.remove, str(FOLDER))
        import compose
        cls.compose = compose
        cls.captions = tomllib.loads((FOLDER / "captions.toml").read_text())
        cls.example = tomllib.loads((FOLDER / "config.example.toml").read_text())["device"]

    def test_every_scene_has_a_caption(self):
        self.assertEqual({*self.compose.ORDER, "large", "feature", "youtube-ko", "youtube-en"}, set(self.captions))

    def test_a_picture_has_the_size_the_store_wants(self):
        for device in self.example:
            wide, high = device["store"]
            screen = Image.new("RGB", (wide // 4, high // 4), "red")
            made = self.compose.picture(screen, self.captions["terminals"], (wide, high))
            self.assertEqual(made.size, (wide, high))
            self.assertEqual(made.getpixel((wide // 2, high * 2 // 3)), (255, 0, 0), "the screen shows")

    def test_the_banner_has_googles_size(self):
        made = self.compose.feature(Image.new("RGB", (330, 717)), Image.new("RGB", (688, 516)), self.captions["feature"])
        self.assertEqual(made.size, (4096, 2000), "four times the size, saved at both")

    def test_the_example_names_no_real_device(self):
        self.assertNotIn("serial", {key for device in self.example for key in device})


if __name__ == "__main__":
    unittest.main()
