"""Exercise the AppKit pinch bridge's touch and magnification lifecycles."""

import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]


@unittest.skipUnless(sys.platform == "darwin", "AppKit requires macOS")
class TrackpadTests(unittest.TestCase):
    def test_gpui_pinch_and_pan(self):
        with tempfile.TemporaryDirectory(prefix="gpui-trackpad-") as directory:
            executable = Path(directory) / "gpui-trackpad-test"
            subprocess.run(
                [
                    "clang", "-fobjc-arc",
                    str(ROOT / "tests/native/gpui_trackpad_test.m"),
                    str(ROOT / "frontends/gpui/src/tab_strip_macos.m"),
                    "-framework", "AppKit", "-framework", "Carbon",
                    "-o", str(executable),
                ],
                check=True, timeout=60,
            )
            subprocess.run([str(executable)], check=True, timeout=15)


if __name__ == "__main__":
    unittest.main()
