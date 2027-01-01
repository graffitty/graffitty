"""The Linux build names, compiles and checks the Graffitty release."""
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
    def test_the_release_names_its_folder_and_archive(self):
        for arch in ("arm64", "x86_64"):
            self.assertEqual(build_native.release(arch), (f"linux-{arch}", f"graffitty-linux-{arch}.tar.gz"))

    def test_the_container_collects_what_the_native_build_writes(self):
        for arch in ("arm64", "x86_64"):
            self.assertEqual(build_container.outputs(arch), build_native.release(arch))

    def test_the_app_is_a_locked_release_build(self):
        command = build_native.gpui_build()
        self.assertEqual(command[:2], ("cargo", "build"))
        for flag in ("--release", "--locked"):
            self.assertIn(flag, command)
        self.assertEqual(command[command.index("-p") + 1], "graffitty-gpui")
        self.assertEqual(command[command.index("--bin") + 1], "graffitty-gpui")

    def test_the_app_is_not_started_for_its_version(self):
        output = Path("/bundle")
        release = build_native.probed(output)
        self.assertNotIn(output / "gft-gui", release, "the app has no --version that keeps its window closed")
        self.assertIn(output / "tools/gft", release)
        self.assertIn(output / "filetree/nvim/bin/nvim", release)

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

    def test_onnxruntime_linux_release_pins_both_arches_and_dynamic_link_env(self):
        for arch in ("arm64", "x86_64"):
            url, digest, folder = build_native.ONNXRUNTIME_RELEASES[arch]
            self.assertTrue(url.startswith("https://github.com/microsoft/onnxruntime/releases/download/"))
            self.assertEqual(len(digest), 64)
            self.assertIn(build_native.ONNXRUNTIME_VERSION, folder)
        env = build_native.gpui_env(Path("/cache/ort"), {"RUSTFLAGS": "-C target-cpu=generic"})
        self.assertEqual(env["ORT_LIB_PATH"], "/cache/ort/lib")
        self.assertEqual(env["ORT_PREFER_DYNAMIC_LINK"], "1")
        self.assertEqual(env["RUSTFLAGS"], "-C target-cpu=generic -C link-arg=-Wl,-rpath,/cache/ort/lib")

    def test_prepare_onnxruntime_extracts_cleanly_in_shared_cache(self):
        import hashlib
        import io
        import tarfile
        from unittest.mock import patch

        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            cache, build = root / "cache", root / "build"
            cache.mkdir()
            build.mkdir()
            folder = f"onnxruntime-linux-x64-{build_native.ONNXRUNTIME_VERSION}"
            buf = io.BytesIO()
            with tarfile.open(fileobj=buf, mode="w:gz") as tar:
                for rel, body in ((f"{folder}/lib/libonnxruntime.so.1", b"\x7fELF"), (f"{folder}/LICENSE", b"MIT\n")):
                    info = tarfile.TarInfo(rel)
                    info.size = len(body)
                    tar.addfile(info, io.BytesIO(body))
            payload = buf.getvalue()
            (cache / f"{folder}.tgz").write_bytes(payload)
            fake = {"x86_64": ("https://example.invalid/ort.tgz", hashlib.sha256(payload).hexdigest(), folder)}
            with patch.dict(build_native.ONNXRUNTIME_RELEASES, fake, clear=False):
                runtime = build_native.prepare_onnxruntime("x86_64", build, cache)
            self.assertTrue((runtime / "lib/libonnxruntime.so.1").is_file())
            self.assertTrue((cache / f"{folder}.tgz").is_file(), "cached archive kept intact")


if __name__ == "__main__":
    unittest.main()
