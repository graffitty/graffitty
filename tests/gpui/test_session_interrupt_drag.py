"""Exercise the interrupt-and-drag pixel checks without running GPUI."""
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from PIL import Image

from session_interrupt_drag import check_motion, verify


class InterruptDragTests(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.folder = Path(temp.name)

    def paint(self, label, name, step=0, width=80, ghost=False):
        image = Image.new("RGB", (216, 120))
        color = "magenta" if name == "alpha" else "cyan"
        x, y = 8 + 4 * step, 8 + 2 * step
        if width:
            image.paste(color, (x, y, x + width, y + 40))
        if ghost:
            image.paste("cyan" if name == "alpha" else "magenta", (132, 8, 212, 48))
        image.save(self.folder / f"{label}.png")

    def fixture(self):
        for name in ("alpha", "beta"):
            self.paint(f"reference-{name}", name)
            for mode in ("fly-away", "fly-away-and-in"):
                label = f"{mode}-{name}"
                self.paint(f"{label}-landed", name, width=48)
                for step in range(10):
                    self.paint(f"{label}-drag-{step}", name, step, width=68)
                self.paint(f"{label}-dropped", name, 9, width=68)

    def test_exact_retention_thresholds_and_drop_position(self):
        self.fixture()
        report = verify(self.folder)
        self.assertEqual(len(report["trials"]), 4)
        for trial in report["trials"].values():
            self.assertEqual(trial["travel"], [36, 18])
        for stage, step, width in [("landed", 0, 44), ("drag-5", 5, 64), ("dropped", 9, 64)]:
            with self.subTest(stage=stage):
                label = f"fly-away-alpha-{stage}"
                self.paint(label, "alpha", step, width)
                with self.assertRaisesRegex(ValueError, label):
                    verify(self.folder)
                self.paint(label, "alpha", step, 48 if stage == "landed" else 68)

    def test_missing_or_small_reference_cannot_validate_a_blank_flight(self):
        with self.assertRaises(FileNotFoundError):
            verify(self.folder)
        self.paint("reference-alpha", "alpha", width=16)  # Exactly 40 samples.
        self.paint("reference-beta", "beta")
        with self.assertRaisesRegex(ValueError, "reference-alpha"):
            verify(self.folder)

    def test_missing_destination_and_a_visible_previous_session_both_fail(self):
        self.fixture()
        label = "fly-away-and-in-beta-drag-3"
        for name, width, ghost in [("beta", 0, False), ("alpha", 80, False), ("beta", 80, True)]:
            with self.subTest(name=name, width=width, ghost=ghost):
                self.paint(label, name, 3, width, ghost)
                with self.assertRaisesRegex(ValueError, label):
                    verify(self.folder)

    def test_frozen_ink_jumps_and_a_snap_back_on_drop_fail(self):
        frames = {f"drag-{i}": dict(center=[4 * i, 2 * i]) for i in range(10)}
        frames["dropped"] = frames["drag-9"]
        for bad in [
            dict.fromkeys(frames, frames["drag-0"]),
            frames | {"drag-5": frames["drag-0"]},
            frames | {"dropped": frames["drag-0"]},
        ]:
            with self.assertRaises(ValueError):
                check_motion("trial", bad)


if __name__ == "__main__":
    unittest.main()
