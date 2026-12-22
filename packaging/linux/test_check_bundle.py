"""check_bundle.py accepts the Graffitty (GPUI) release bundle and names what
is wrong otherwise. The Godot bundle is checked only as a regression bundle.
Fixtures are fake ELF headers; nothing from a bundle is run."""
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import tarfile
import tempfile
import unittest

HERE = Path(__file__).parent


def load(name):
    spec = importlib.util.spec_from_file_location(name, HERE / f"{name}.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


check_bundle = load("check_bundle")
build_native = load("build_native")


def elf(arch="x86_64", tail=b""):
    """A 64-byte little-endian ELF64 header for `arch`, then `tail`."""
    header = bytearray(64)
    header[:6] = b"\x7fELF\x02\x01"
    header[18:20] = check_bundle.ELF_MACHINES[arch].to_bytes(2, "little")
    return bytes(header) + tail


def write_sums(bundle):
    names = sorted(p.relative_to(bundle).as_posix() for p in bundle.rglob("*")
                   if p.is_file() and p.name != "SHA256SUMS")
    (bundle / "SHA256SUMS").write_text(
        "".join(f"{hashlib.sha256((bundle / n).read_bytes()).hexdigest()}  {n}\n" for n in names))


def write_bundle(bundle, arch="x86_64", godot=False):
    """A minimal exported bundle: the GPUI release, or the Godot regression one."""
    (bundle / "tools").mkdir(parents=True)
    (bundle / "gft-gui").write_bytes(elf(arch, b"\0" * 12 + check_bundle.GODOT_PACK_MAGIC if godot else b"app"))
    (bundle / "tools/gft").write_bytes(elf(arch, b"cli"))
    for name in ("gft-gui", "tools/gft"):
        (bundle / name).chmod(0o755)
    (bundle / "gft").symlink_to("tools/gft")
    for size in check_bundle.ICON_SIZES:
        icon = bundle / f"icons/hicolor/{size}x{size}/apps/graffitty.png"
        icon.parent.mkdir(parents=True)
        icon.write_bytes(b"png")
    (bundle / "filetree/nvim/bin").mkdir(parents=True)
    (bundle / "filetree/nvim/bin/nvim").write_bytes(elf(arch))
    (bundle / "filetree/vi").symlink_to("nvim/bin/nvim")
    (bundle / "install.py").write_text("")
    (bundle / "PLATFORM").write_text(f"linux-{arch}\n")
    (bundle / "build.json").write_text(json.dumps({"architecture": arch, "frontend": "godot" if godot else "gpui"}))
    write_sums(bundle)
    return bundle


def archive(folder, bundle, name):
    path = folder / name
    with tarfile.open(path, "w:gz", compresslevel=1) as tar:
        tar.add(bundle, arcname="graffitty")
    return path


class ReleaseBundleTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.root = Path(self.temporary.name)
        self.bundle = write_bundle(self.root / "linux-x86_64")

    def tearDown(self):
        self.temporary.cleanup()

    def assertProblem(self, text, godot_regression=False):
        found = check_bundle.problems(self.bundle, godot_regression)
        self.assertTrue(any(text in problem for problem in found), found)

    def test_the_gpui_release_bundle_passes(self):
        self.assertEqual(check_bundle.problems(self.bundle), [])
        self.assertEqual(check_bundle.main([str(self.bundle)]), 0)

    def test_gft_must_be_the_relative_tools_gft_link(self):
        link = self.bundle / "gft"
        for target in ("gft-gui", str(self.bundle / "tools/gft"), "./tools/gft"):
            with self.subTest(target=target):
                link.unlink()
                link.symlink_to(target)
                write_sums(self.bundle)
                self.assertProblem("not tools/gft")
        link.unlink()
        write_sums(self.bundle)
        self.assertProblem("gft is not a symlink to tools/gft")
        link.write_bytes((self.bundle / "tools/gft").read_bytes())
        write_sums(self.bundle)
        self.assertProblem("gft is not a symlink to tools/gft")

    def test_the_app_and_cli_are_executable_elf_files_for_the_platform(self):
        app = self.bundle / "gft-gui"
        app.chmod(0o644)
        self.assertProblem("gft-gui is not executable")
        app.write_text("#!/bin/sh\nexec godot\n")
        app.chmod(0o755)
        write_sums(self.bundle)
        self.assertProblem("gft-gui is not a 64-bit ELF executable")
        (self.bundle / "tools/gft").write_bytes(elf("arm64"))
        write_sums(self.bundle)
        self.assertProblem("tools/gft is built for ELF machine 183, not x86_64")
        (self.bundle / "tools/gft").unlink()
        (self.bundle / "tools/gft").symlink_to("../gft-gui")
        self.assertProblem("tools/gft is not a regular file")

    def test_a_godot_export_is_not_the_release_app(self):
        (self.bundle / "gft-gui").write_bytes(elf(tail=b"pck" + check_bundle.GODOT_PACK_MAGIC))
        write_sums(self.bundle)
        self.assertProblem("gft-gui is a Godot export")

    def test_platform_build_and_icons_agree(self):
        (self.bundle / "build.json").write_text(json.dumps({"architecture": "arm64"}))
        write_sums(self.bundle)
        self.assertProblem("build.json architecture is 'arm64', PLATFORM is x86_64")
        (self.bundle / "PLATFORM").write_text("linux-arm64-glibc\n")
        write_sums(self.bundle)
        self.assertProblem("PLATFORM is 'linux-arm64-glibc'")
        (self.bundle / "icons/hicolor/512x512/apps/graffitty.png").unlink()
        self.assertProblem("missing the 512x512 application icon")

    def test_manifest_must_identify_the_selected_frontend(self):
        (self.bundle / "build.json").write_text(json.dumps({"architecture": "x86_64", "frontend": "godot"}))
        write_sums(self.bundle)
        self.assertProblem("build.json frontend must be gpui")

    def test_repeated_checksums_are_rejected(self):
        sums = self.bundle / "SHA256SUMS"
        sums.write_text(sums.read_text() * 2)
        self.assertProblem("SHA256SUMS repeats")

    def test_checksums_cover_every_file_with_its_current_hash(self):
        (self.bundle / "install.py").write_text("changed")
        self.assertProblem("SHA256SUMS does not match install.py")
        write_sums(self.bundle)
        (self.bundle / "tools/extra.py").write_text("")
        self.assertProblem("SHA256SUMS does not cover tools/extra.py")
        with (self.bundle / "SHA256SUMS").open("a") as sums:
            sums.write(f"{'0' * 64}  ../outside\n")
        self.assertProblem("is not '<sha256>  <bundle path>'")

    def test_links_stay_inside_the_bundle(self):
        (self.bundle / "filetree/escape").symlink_to("../../outside")
        self.assertProblem("filetree/escape links outside the bundle")

    def test_the_archive_holds_one_release_folder_under_its_release_name(self):
        name = check_bundle.archive_name("x86_64")
        self.assertEqual(name, build_native.release("x86_64")[1])
        self.assertEqual(check_bundle.archive_problems(archive(self.root, self.bundle, name)), [])
        self.assertEqual(check_bundle.main([str(self.root / name)]), 0)
        wrong = archive(self.root, self.bundle, check_bundle.archive_name("x86_64", godot_regression=True))
        self.assertTrue(any("should be named" in p for p in check_bundle.archive_problems(wrong)))
        stray = self.root / "stray.tar.gz"
        with tarfile.open(stray, "w:gz") as tar:
            tar.add(self.bundle / "install.py", arcname="install.py")
        self.assertIn("outside one graffitty folder", check_bundle.archive_problems(stray)[0])

    def test_install_sh_accepts_the_same_bundle(self):
        """The check and the installer's bundle_ok agree on the 0.0.16 layout."""
        script = (HERE.parent / "install.sh").read_text().rsplit('main "$@"', 1)[0]
        script += '\nversion=v0.0.16\narch=x86_64\nsha_check() { return 0; }\nbundle_ok "$BUNDLE"\n'
        env = dict(os.environ, BUNDLE=str(self.bundle))
        self.assertEqual(subprocess.run(["sh"], input=script, text=True, env=env, check=False).returncode, 0)
        (self.bundle / "gft").unlink()
        self.assertNotEqual(subprocess.run(["sh"], input=script, text=True, env=env, check=False).returncode, 0)
        self.assertProblem("gft is not a symlink to tools/gft")


class GodotRegressionBundleTests(unittest.TestCase):
    """Regression only: the Godot bundle keeps its own archive name and app."""

    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.root = Path(self.temporary.name)
        self.bundle = write_bundle(self.root / "godot-linux-arm64", "arm64", godot=True)

    def tearDown(self):
        self.temporary.cleanup()

    def test_godot_regression_bundle_passes_only_as_regression(self):
        self.assertEqual(check_bundle.problems(self.bundle, godot_regression=True), [])
        self.assertTrue(any("Godot export" in p for p in check_bundle.problems(self.bundle)))
        self.assertEqual(check_bundle.main([str(self.bundle)]), 1)
        self.assertEqual(check_bundle.main(["--godot-regression", str(self.bundle)]), 0)

    def test_godot_regression_bundle_needs_a_godot_app_and_its_own_archive_name(self):
        name = check_bundle.archive_name("arm64", godot_regression=True)
        self.assertEqual(name, build_native.release("arm64", godot_regression=True)[1])
        self.assertEqual(check_bundle.archive_problems(archive(self.root, self.bundle, name), True), [])
        (self.bundle / "gft-gui").write_bytes(elf("arm64", b"app"))
        write_sums(self.bundle)
        self.assertTrue(any("not a Godot export" in p
                            for p in check_bundle.problems(self.bundle, godot_regression=True)))

    def test_godot_regression_bundle_may_omit_the_gft_link_but_not_misdirect_it(self):
        (self.bundle / "gft").unlink()
        write_sums(self.bundle)
        self.assertEqual(check_bundle.problems(self.bundle, godot_regression=True), [])
        (self.bundle / "gft").symlink_to("gft-gui")
        write_sums(self.bundle)
        self.assertTrue(any("not tools/gft" in p for p in check_bundle.problems(self.bundle, godot_regression=True)))


if __name__ == "__main__":
    unittest.main()
