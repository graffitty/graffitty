"""A Linux build is the Graffitty (GPUI) release unless the Godot regression
bundle is asked for, which then gets names of its own."""
import importlib.util
import os
from pathlib import Path
import tempfile
import unittest

HERE = Path(__file__).parent


def load(name):
    spec = importlib.util.spec_from_file_location(name, HERE / f"{name}.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


build_native = load("build_native")
build_container = load("build_container")


class ReleaseTest(unittest.TestCase):
    def test_the_release_is_the_app_and_godot_has_its_own_names(self):
        for arch in ("arm64", "x86_64"):
            self.assertEqual(build_native.release(arch), (f"linux-{arch}", f"graffitty-linux-{arch}.tar.gz"))
            self.assertEqual(build_native.release(arch, godot_regression=True),
                             (f"godot-linux-{arch}", f"graffitty-godot-linux-{arch}.tar.gz"))

    def test_the_container_collects_what_the_native_build_writes(self):
        for arch in ("arm64", "x86_64"):
            for godot in (False, True):
                self.assertEqual(build_container.outputs(arch, godot), build_native.release(arch, godot))

    def test_the_app_is_a_locked_release_build(self):
        command = build_native.gpui_build()
        self.assertEqual(command[:2], ("cargo", "build"))
        for flag in ("--release", "--locked"):
            self.assertIn(flag, command)
        self.assertEqual(command[command.index("-p") + 1], "graffitty-gpui")
        self.assertEqual(command[command.index("--bin") + 1], "graffitty-gpui")

    def test_only_godot_is_started_for_its_version(self):
        output = Path("/bundle")
        release = build_native.probed(output)
        self.assertNotIn(output / "gft-gui", release, "the app has no --version that keeps its window closed")
        self.assertIn(output / "tools/gft", release)
        self.assertIn(output / "filetree/nvim/bin/nvim", release)
        self.assertIn(output / "gft-gui", build_native.probed(output, godot_regression=True))

    def test_the_app_executable_is_checked_without_running_it(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            app = root / "gft-gui"
            app.write_bytes(b"\x7fELF" + bytes(60))
            app.chmod(0o644)
            self.assertFalse(build_native.elf_executable(app), "not executable")
            app.chmod(0o755)
            self.assertTrue(build_native.elf_executable(app))
            script = root / "script"
            script.write_text("#!/bin/sh\n")
            script.chmod(0o755)
            self.assertFalse(build_native.elf_executable(script), "a script is not the app")
            self.assertFalse(build_native.elf_executable(root / "missing"))
            self.assertTrue(os.access(app, os.X_OK))

    def test_the_container_has_the_apps_build_libraries(self):
        dockerfile = (HERE / "containers/linux.Dockerfile").read_text()
        for package in ("libxkbcommon-dev", "libxkbcommon-x11-dev", "libwayland-dev", "libvulkan-dev",
                        "libfontconfig1-dev", "libfreetype-dev", "libasound2-dev", "libudev-dev", "libssl-dev"):
            self.assertIn(package, dockerfile.split(), package)
        self.assertIn("FROM ubuntu:22.04", dockerfile, "the glibc 2.35 baseline")


if __name__ == "__main__":
    unittest.main()
