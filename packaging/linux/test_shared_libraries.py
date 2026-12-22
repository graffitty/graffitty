import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from shared_libraries import CHROME_SYSTEM, SYSTEM, bundle, dependencies, needed


class DependencyTests(unittest.TestCase):
    def test_system_boundaries(self):
        for name in ("libc.so.6", "libm.so.6", "libGLX.so.0", "libvulkan.so.1",
                     "libX11.so.6", "libwayland-client.so.0", "ld-linux-aarch64.so.1",
                     "libstdc++.so.6", "libgcc_s.so.1",
                     "libxkbcommon.so.0", "libxkbcommon-x11.so.0",
                     "libasound.so.2", "libfontconfig.so.1", "libfreetype.so.6"):
            self.assertIsNotNone(SYSTEM.fullmatch(name), name)
        for name in ("libssl.so.3", "libcrypto.so.3", "libcef.so", "ld-musl-aarch64.so.1"):
            self.assertIsNone(SYSTEM.fullmatch(name), name)

    def test_chromium_takes_chromes_usual_libraries_from_the_system(self):
        for name in ("libnss3.so", "libnspr4.so", "libsmime3.so", "libglib-2.0.so.0", "libgio-2.0.so.0",
                     "libatk-bridge-2.0.so.0", "libcups.so.2", "libpango-1.0.so.0", "libcairo.so.2", "libasound.so.2"):
            self.assertIsNotNone(CHROME_SYSTEM.fullmatch(name), name)
        for name in ("libstdc++.so.6", "libcef.so", "libvk_swiftshader.so", "libEGL.so"):
            self.assertIsNone(CHROME_SYSTEM.fullmatch(name), name)

    @patch("shared_libraries.subprocess.check_output")
    def test_needed_reads_only_direct_dependencies(self, check_output):
        check_output.return_value = (
            " 0x0000000000000001 (NEEDED)             Shared library: [libcef.so]\n"
            " 0x0000000000000001 (NEEDED)             Shared library: [libstdc++.so.6]\n"
            " 0x000000000000001d (RUNPATH)            Library runpath: [$ORIGIN]\n")
        self.assertEqual(needed(Path("graffitty_chromium")), ["libcef.so", "libstdc++.so.6"])

    @patch("shared_libraries.subprocess.run")
    def test_loader_without_arrow(self, run):
        loader = Path("/lib64/ld-linux-x86-64.so.2")
        run.return_value = subprocess.CompletedProcess([], 0, f"  {loader} (0x123)\n", "")
        self.assertEqual(dependencies(Path("app")), [(loader.name, loader)])

    @patch("shared_libraries.subprocess.run")
    def test_parse(self, run):
        run.return_value = subprocess.CompletedProcess([], 0,
            "linux-vdso.so.1 (0x123)\n libstdc++.so.6 => /usr/lib/libstdc++.so.6 (0x456)\n", "")
        self.assertEqual(dependencies(Path("app")),
                         [("libstdc++.so.6", Path("/usr/lib/libstdc++.so.6"))])

    @patch("shared_libraries.subprocess.run")
    def test_dependency_path_with_spaces(self, run):
        run.return_value = subprocess.CompletedProcess([], 0,
            " libprivate.so => /tmp/build with spaces/libprivate.so (0x456)\n", "")
        self.assertEqual(dependencies(Path("app")),
                         [("libprivate.so", Path("/tmp/build with spaces/libprivate.so"))])

    @patch("shared_libraries.subprocess.run")
    def test_missing_rejected(self, run):
        run.return_value = subprocess.CompletedProcess([], 0, "libfoo.so => not found\n", "")
        with self.assertRaises(RuntimeError):
            dependencies(Path("app"))

    def test_bundle_keeps_gpui_audio_font_and_xkb_libraries_on_system(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            sysroot = root / "sysroot"
            sysroot.mkdir()
            for name in ("libc.so.6", "libasound.so.2", "libfontconfig.so.1",
                         "libfreetype.so.6", "libxkbcommon-x11.so.0", "libprivate.so.1"):
                (sysroot / name).write_bytes(b"\x7fELF" + name.encode())
            stage = root / "bundle"
            stage.mkdir()
            (stage / "gft-gui").write_bytes(b"\x7fELFgui")

            def fake_dependencies(binary):
                if binary.name == "gft-gui":
                    bundled = stage / "lib/libprivate.so.1"
                    private = bundled if bundled.exists() else sysroot / "libprivate.so.1"
                    return [
                        ("libc.so.6", sysroot / "libc.so.6"),
                        ("libasound.so.2", sysroot / "libasound.so.2"),
                        ("libfontconfig.so.1", sysroot / "libfontconfig.so.1"),
                        ("libfreetype.so.6", sysroot / "libfreetype.so.6"),
                        ("libxkbcommon-x11.so.0", sysroot / "libxkbcommon-x11.so.0"),
                        ("libprivate.so.1", private),
                        # Pulled in by system X11 libraries on Ubuntu.
                        ("libbsd.so.0", sysroot / "libbsd.so.0"),
                    ]
                return [("libc.so.6", sysroot / "libc.so.6")]

            def fake_needed(binary):
                return [name for name, _ in fake_dependencies(binary) if name != "libbsd.so.0"]

            with patch("shared_libraries.needed", side_effect=fake_needed), \
                 patch("shared_libraries.shutil.which", return_value="/usr/bin/patchelf"), \
                 patch("shared_libraries.dependencies", side_effect=fake_dependencies), \
                 patch("shared_libraries.subprocess.check_output", return_value=""), \
                 patch("shared_libraries.subprocess.run"):
                bundle(stage)

            self.assertEqual([p.name for p in (stage / "lib").iterdir()], ["libprivate.so.1"])
            report = (stage / "DEPENDENCIES.txt").read_text()
            for name in ("libasound.so.2", "libfontconfig.so.1", "libfreetype.so.6", "libxkbcommon-x11.so.0"):
                self.assertIn(f"  {name}: system\n", report)
            self.assertIn("  libprivate.so.1: bundled\n", report)


if __name__ == "__main__":
    unittest.main()
