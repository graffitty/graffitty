"""Stage real Linux bundles from small fake build outputs.

Only the ELF tools (patchelf, readelf) and git are replaced. Everything else
copies, checksums and archives as a release build does, into a temporary
dist/.
"""
import contextlib
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import build_native  # noqa: E402
import check_bundle  # noqa: E402
import prepare_bundle  # noqa: E402

ARCH = "x86_64"
ICON_SIZES = (16, 22, 24, 32, 48, 64, 96, 128, 256, 512)
# The start of a 64-bit little-endian x86-64 ELF executable.
ELF = b"\x7fELF\x02\x01\x01" + bytes(9) + (2).to_bytes(2, "little") + (62).to_bytes(2, "little")


class Fixture:
    """Fake build outputs, plus the dist/ folder a run writes."""

    def __init__(self, root: Path):
        self.root = root
        self.dist = root / "dist"
        self.server = root / "out/gft"
        self.gpui = root / "out/graffitty-gpui"
        for path, data in ((self.server, ELF + b"fake gft"), (self.gpui, ELF + b"fake gpui")):
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
            path.chmod(0o755)
        self.chromium = root / "chromium"
        self.chromium.mkdir()
        for name in prepare_bundle.CHROMIUM_FILES:
            (self.chromium / name).write_text(f"chromium {name}\n")
        self.filetree = root / "filetree"
        (self.filetree / "licenses").mkdir(parents=True)
        (self.filetree / "manifest.json").write_text(json.dumps({"platform": "linux-x86_64"}))
        (self.filetree / "licenses/neovim-LICENSE.txt").write_text("neovim\n")
        (self.filetree / "nvim/bin").mkdir(parents=True)
        (self.filetree / "nvim/bin/nvim").write_text("nvim\n")
        (self.filetree / "vim").symlink_to("nvim/bin/nvim")
        self.ffmpeg = root / "ffmpeg/COPYING.LGPLv2.1"
        self.ffmpeg.parent.mkdir()
        self.ffmpeg.write_text("lgpl\n")
        self.bundled = []

    def common(self):
        return ["--server", str(self.server), "--chromium-runtime", str(self.chromium),
                "--filetree-runtime", str(self.filetree)]

    def run(self):
        _, args = prepare_bundle.parse(["--gpui", str(self.gpui), *self.common()])

        def bundle(output, runtimes=()):
            self.bundled.append(runtimes)
            (output / "lib").mkdir()
            (output / "DEPENDENCIES.txt").write_text("fake\n")

        with contextlib.ExitStack() as stack:
            for name, value in (
                ("bundle", bundle),
                ("audit", lambda output, arch: {"elf_count": 3, "glibc_required": "2.35"}),
                ("needed", lambda binary: ["libc.so.6"]),
                ("source_state", lambda: {"source_commit": "0" * 40, "source_dirty": False}),
                ("ffmpeg_license", lambda arch: self.ffmpeg),
            ):
                stack.enter_context(patch.object(prepare_bundle, name, value))
            stack.enter_context(contextlib.redirect_stdout(io.StringIO()))
            self.problems = prepare_bundle.missing_inputs(args, ARCH)
            return prepare_bundle.prepare(args, ARCH, dist=self.dist)


def install_sh_accepts(bundle: Path, version: str = "v0.0.16") -> bool:
    """install.sh's own completeness and SHA256SUMS check (bundle_ok) for a release tag."""
    script = (HERE.parent / "install.sh").read_text().rsplit('main "$@"', 1)[0]
    script += f'\narch=x86_64\nversion={version}\nsha_tool\nbundle_ok "$BUNDLE"\n'
    return subprocess.run(["sh"], input=script, text=True, env=dict(os.environ, BUNDLE=str(bundle))).returncode == 0


class PrepareBundleTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.fixture = Fixture(Path(temporary.name).resolve())

    def assert_shared_contents(self, output):
        self.assertEqual((output / "tools/gft").read_bytes(), ELF + b"fake gft")
        for name in ("install.py", "tools/install_shell_integration.py", "tools/install_context_menu.py",
                     "tools/shell-integration/integration.sh", "skills/graffitty/SKILL.md",
                     "skills/terminal-chromium/SKILL.md", "DEPENDENCIES.txt"):
            self.assertTrue((output / name).is_file(), name)
        for size in ICON_SIZES:
            self.assertTrue((output / f"icons/hicolor/{size}x{size}/apps/graffitty.png").is_file(), size)
        for name in prepare_bundle.CHROMIUM_FILES:
            self.assertEqual((output / "chromium-linux" / name).read_text(), f"chromium {name}\n")
        self.assertEqual((output / "chromium-host-path.txt").read_text(), "chromium-linux/graffitty_chromium\n")
        self.assertEqual(os.readlink(output / "filetree/vim"), "nvim/bin/nvim", "filetree links stay links")
        self.assertEqual((output / "PLATFORM").read_text(), "linux-x86_64\n")
        licenses = {path.name for path in (output / "licenses").iterdir()}
        for name in ("Graffitty-LICENSE.txt", "Graffitty-NOTICE.txt", "bundled-fonts-OFL.txt", "godotty-LICENSE.txt",
                     "herdr-LICENSE.txt", "herdr-app-LICENSE.txt", "herdr-core-LICENSE.txt", "vue-flow-LICENSE.txt",
                     "portable-pty-LICENSE.txt", "FFmpeg-LGPLv2.1.txt", "CEF-LICENSE.txt", "Chromium-CREDITS.html",
                     "filetree-neovim-LICENSE.txt"):
            self.assertIn(name, licenses)
        # Every file is listed with its checksum, and the list verifies.
        listed = {line.split("  ", 1)[1] for line in (output / "SHA256SUMS").read_text().splitlines()}
        files = {str(path.relative_to(output)) for path in output.rglob("*") if path.is_file()} - {"SHA256SUMS"}
        self.assertEqual(listed, files)
        self.assertEqual(self.fixture.bundled, [("chromium-linux",)], "runtime dependencies are bundled once")
        return licenses

    def test_the_release_stages_the_gpui_app_as_gft_gui_beside_a_gft_link(self):
        archive = self.fixture.run()
        self.assertEqual(self.fixture.problems, [])
        dist = self.fixture.dist
        self.assertEqual(archive, dist / "graffitty-linux-x86_64.tar.gz")
        self.assertEqual(sorted(path.name for path in dist.iterdir()), ["graffitty-linux-x86_64.tar.gz", "linux-x86_64"])
        output = dist / "linux-x86_64"
        self.assertEqual((output / "gft-gui").read_bytes(), ELF + b"fake gpui")
        self.assertTrue(os.access(output / "gft-gui", os.X_OK))
        # The app starts the gft beside its own executable.
        self.assertEqual(os.readlink(output / "gft"), "tools/gft")
        self.assertEqual((output / "gft").resolve(), (output / "tools/gft").resolve())
        licenses = self.assert_shared_contents(output)
        self.assertTrue(install_sh_accepts(output), "install.sh accepts the staged release")
        self.assertEqual(check_bundle.problems(output), [])
        self.assertEqual(check_bundle.archive_problems(archive), [])
        self.assertEqual((output.name, archive.name), build_native.release(ARCH))
        self.assertIn("gpui-LICENSE.txt", licenses)
        self.assertEqual(json.loads((output / "build.json").read_text())["frontend"], "gpui")
        with tarfile.open(archive) as tar:
            names = tar.getnames()
            self.assertTrue(all(name == "graffitty" or name.startswith("graffitty/") for name in names))
            link = tar.getmember("graffitty/gft")
            self.assertTrue(link.issym())
            self.assertEqual(link.linkname, "tools/gft")
            self.assertTrue(tar.getmember("graffitty/gft-gui").mode & 0o100)
            self.assertIn("graffitty/SHA256SUMS", names)

    def test_missing_inputs_are_named_before_anything_is_written(self):
        fixture = self.fixture
        (fixture.chromium / "libcef.so").unlink()
        (fixture.filetree / "manifest.json").write_text(json.dumps({"platform": "linux-aarch64"}))
        _, args = prepare_bundle.parse(["--gpui", str(fixture.root / "missing"), *fixture.common()])
        with patch.object(prepare_bundle, "ffmpeg_license", lambda arch: fixture.ffmpeg):
            problems = prepare_bundle.missing_inputs(args, ARCH)
        self.assertEqual(problems, [f"Build the native dependency first: {fixture.root / 'missing'}",
                                    "The filetree runtime was built for another platform",
                                    "Missing Chromium runtime file: libcef.so"])
        self.assertFalse(fixture.dist.exists())

    def test_an_existing_bundle_is_never_replaced(self):
        (self.fixture.dist / "linux-x86_64").mkdir(parents=True)
        with self.assertRaises(SystemExit):
            self.fixture.run()
        self.assertFalse((self.fixture.dist / "graffitty-linux-x86_64.tar.gz").exists())

    def test_onnxruntime_notices_are_validated_and_staged(self):
        ort = self.fixture.root / "ort"
        ort.mkdir()
        _, args = prepare_bundle.parse(["--gpui", str(self.fixture.gpui), "--onnxruntime", str(ort), *self.fixture.common()])
        with patch.object(prepare_bundle, "ffmpeg_license", lambda arch: self.fixture.ffmpeg):
            problems = prepare_bundle.missing_inputs(args, ARCH)
        self.assertEqual(problems, [
            "Missing ONNX Runtime notice file: LICENSE",
            "Missing ONNX Runtime notice file: ThirdPartyNotices.txt",
        ])
        (ort / "LICENSE").write_text("MIT\n")
        (ort / "ThirdPartyNotices.txt").write_text("notices\n")
        with contextlib.ExitStack() as stack:
            def fake_bundle(output, runtimes=()):
                (output / "lib").mkdir()
                (output / "DEPENDENCIES.txt").write_text("fake\n")
            for name, value in (
                ("bundle", fake_bundle),
                ("audit", lambda output, arch: {"elf_count": 3, "glibc_required": "2.35"}),
                ("needed", lambda binary: ["libc.so.6"]),
                ("source_state", lambda: {"source_commit": "0" * 40, "source_dirty": False}),
                ("ffmpeg_license", lambda arch: self.fixture.ffmpeg),
            ):
                stack.enter_context(patch.object(prepare_bundle, name, value))
            stack.enter_context(contextlib.redirect_stdout(io.StringIO()))
            self.assertEqual(prepare_bundle.missing_inputs(args, ARCH), [])
            prepare_bundle.prepare(args, ARCH, dist=self.fixture.dist)
        output = self.fixture.dist / "linux-x86_64"
        self.assertEqual((output / "licenses/ONNXRuntime-LICENSE.txt").read_text(), "MIT\n")
        self.assertEqual((output / "licenses/ONNXRuntime-ThirdPartyNotices.txt").read_text(), "notices\n")


if __name__ == "__main__":
    unittest.main()
