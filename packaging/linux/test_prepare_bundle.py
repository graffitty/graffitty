"""Stage real Linux bundles from small fake build outputs.

Only the ELF tools (patchelf, readelf) and git are replaced. Everything else
copies, checksums and archives as a release build does, into a temporary
dist/ and build/.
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
FAKE_GODOT = """#!/bin/sh
# Records each call; writes the exported executable like `--export-release Linux <path>`.
printf '%s\\n' "$*" >> "$GODOT_LOG"
# An x86-64 ELF header, then Godot's embedded-pack magic at the end.
if [ "$4" = --export-release ]; then
  printf '\\177ELF\\002\\001\\001\\000\\000\\000\\000\\000\\000\\000\\000\\000\\002\\000\\076\\000GDPC' > "$6"
  chmod 755 "$6"
fi
"""


class Fixture:
    """Fake build outputs, plus the dist/ and build/ folders a run writes."""

    def __init__(self, root: Path):
        self.root = root
        self.dist, self.build = root / "dist", root / "build"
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
        self.extension = root / "libgraffitty.linux.x86_64.so"
        self.extension.write_bytes(b"\x7fELF fake extension")
        self.godot = root / "godot"
        self.godot.write_text(FAKE_GODOT)
        self.godot.chmod(0o755)
        self.godot_log = root / "godot.log"
        self.godot_source = root / "godot-source"
        (self.godot_source / "bin/build_deps/accesskit/licenses").mkdir(parents=True)
        for name in ("LICENSE.txt", "COPYRIGHT.txt"):
            (self.godot_source / name).write_text(f"godot {name}\n")
        (self.godot_source / "bin/build_deps/accesskit/licenses/accesskit.txt").write_text("accesskit\n")
        self.bundled = []

    def common(self):
        return ["--server", str(self.server), "--chromium-runtime", str(self.chromium),
                "--filetree-runtime", str(self.filetree)]

    def run(self, *frontend):
        _, args = prepare_bundle.parse([*frontend, *self.common()])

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
                ("godot_extension", lambda arch: self.extension),
            ):
                stack.enter_context(patch.object(prepare_bundle, name, value))
            stack.enter_context(patch.dict(os.environ, GODOT_LOG=str(self.godot_log)))
            stack.enter_context(contextlib.redirect_stdout(io.StringIO()))
            self.problems = prepare_bundle.missing_inputs(args, ARCH)
            return prepare_bundle.prepare(args, ARCH, dist=self.dist, build=self.build)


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
        archive = self.fixture.run("--gpui", str(self.fixture.gpui))
        self.assertEqual(self.fixture.problems, [], "GPUI needs no Godot inputs")
        dist = self.fixture.dist
        self.assertEqual(archive, dist / "graffitty-linux-x86_64.tar.gz")
        self.assertEqual(sorted(path.name for path in dist.iterdir()), ["graffitty-linux-x86_64.tar.gz", "linux-x86_64"])
        self.assertFalse(self.fixture.build.exists(), "no Godot project is staged")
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
        self.assertFalse({"Godot-LICENSE.txt", "Godot-COPYRIGHT.txt", "accesskit"} & licenses)
        self.assertEqual(json.loads((output / "build.json").read_text())["frontend"], "gpui")
        self.assertFalse(self.fixture.godot_log.exists(), "Godot never runs")
        with tarfile.open(archive) as tar:
            names = tar.getnames()
            self.assertTrue(all(name == "graffitty" or name.startswith("graffitty/") for name in names))
            link = tar.getmember("graffitty/gft")
            self.assertTrue(link.issym())
            self.assertEqual(link.linkname, "tools/gft")
            self.assertTrue(tar.getmember("graffitty/gft-gui").mode & 0o100)
            self.assertIn("graffitty/SHA256SUMS", names)

    def test_the_godot_regression_bundle_has_names_of_its_own(self):
        template = self.fixture.root / "template"
        template.write_text("template\n")
        archive = self.fixture.run("--godot", str(self.fixture.godot), "--template", str(template),
                                   "--godot-source", str(self.fixture.godot_source))
        self.assertEqual(self.fixture.problems, [])
        dist = self.fixture.dist
        self.assertEqual(archive, dist / "graffitty-godot-linux-x86_64.tar.gz")
        self.assertEqual(sorted(path.name for path in dist.iterdir()),
                         ["godot-linux-x86_64", "graffitty-godot-linux-x86_64.tar.gz"])
        output = dist / "godot-linux-x86_64"
        self.assertTrue((output / "gft-gui").read_bytes().endswith(b"GDPC"))
        self.assertFalse(os.path.lexists(output / "gft"), "only the GPUI app looks for gft beside itself")
        calls = self.fixture.godot_log.read_text().splitlines()
        self.assertEqual(len(calls), 2)
        self.assertIn("--editor --import", calls[0])
        self.assertTrue(calls[1].endswith(f"--export-release Linux {output / 'gft-gui'}"))
        project = self.fixture.build / "linux-x86_64/project"
        self.assertEqual((project / "addons/graffitty/bin/libgraffitty.linux.x86_64.so").read_bytes(),
                         b"\x7fELF fake extension")
        self.assertIn("custom_template/release=" + json.dumps(str(template)), (project / "export_presets.cfg").read_text())
        licenses = self.assert_shared_contents(output)
        self.assertFalse(install_sh_accepts(output), "install.sh refuses it as a 0.0.16 release")
        self.assertEqual(check_bundle.problems(output, godot_regression=True), [])
        self.assertEqual(check_bundle.archive_problems(archive, godot_regression=True), [])
        self.assertNotEqual(check_bundle.problems(output), [], "it is not the release")
        self.assertEqual((output.name, archive.name), build_native.release(ARCH, godot_regression=True))
        self.assertTrue({"Godot-LICENSE.txt", "Godot-COPYRIGHT.txt", "accesskit"} <= licenses)
        self.assertNotIn("gpui-LICENSE.txt", licenses)
        self.assertEqual(json.loads((output / "build.json").read_text())["frontend"], "godot")
        with tarfile.open(archive) as tar:
            self.assertTrue(all(name == "graffitty" or name.startswith("graffitty/") for name in tar.getnames()))

    def test_one_frontend_is_required_and_godot_options_stay_with_godot(self):
        common = self.fixture.common()
        for argv in ([*common],
                     ["--gpui", "app", "--godot", "godot", *common],
                     ["--gpui", "app", "--template", "template", *common]):
            with self.subTest(argv=argv), self.assertRaises(SystemExit), contextlib.redirect_stderr(io.StringIO()):
                prepare_bundle.parse(argv)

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
            self.fixture.run("--gpui", str(self.fixture.gpui))
        self.assertFalse((self.fixture.dist / "graffitty-linux-x86_64.tar.gz").exists())


if __name__ == "__main__":
    unittest.main()
