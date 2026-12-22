"""Check staged Chromium permissions without starting a browser or display."""

from pathlib import Path
import plistlib
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "packaging/macos"))
from package_macos import ensure_chromium_executables


class ChromiumPermissions(unittest.TestCase):
    def test_restores_execute_only_on_bundled_programs(self):
        with tempfile.TemporaryDirectory() as tmp:
            host = Path(tmp) / "Host.app"
            helper = host / "Contents/Frameworks/Graffitty Helper (Renderer).app"
            programs = []
            for bundle, name in [(host, "probe"), (helper, "Graffitty Helper (Renderer)")]:
                binary = bundle / "Contents/MacOS" / name
                binary.parent.mkdir(parents=True)
                binary.touch(mode=0o600)
                programs.append(binary)
                (bundle / "Contents/Info.plist").write_bytes(plistlib.dumps({"CFBundleExecutable": name}))
            data = host / "Contents/MacOS/data"
            data.touch(mode=0o600)
            ensure_chromium_executables(host)
            for program in programs:
                self.assertEqual(program.stat().st_mode & 0o777, 0o700)
            self.assertEqual(data.stat().st_mode & 0o777, 0o600)


if __name__ == "__main__":
    unittest.main()
