"""Check native task staging and command construction without building or launching apps."""

import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import tomllib

sys.path[:0] = [str(Path(__file__).resolve().parents[2] / d) for d in ("tools",)]
import build_chromium_video
import build_chromium_video_linux
import mise_tasks as tasks
from build_environment import native_build_environment


class NativeTasksTests(unittest.TestCase):
    def test_dev_builds_then_runs_the_debug_app_on_the_checkouts_gft(self):
        with tempfile.TemporaryDirectory() as name:
            root = Path(name)
            with (
                patch.object(tasks, "ROOT", root),
                patch.object(tasks, "SUFFIX", ""),
                patch.object(tasks, "run") as run,
                patch.object(tasks, "target_directory", return_value=root / "custom target"),
                patch.object(tasks, "restart_if_requested") as restart,
                patch.dict(os.environ, {"MISE_ORIGINAL_CWD": "/tmp/project"}),
            ):
                for key in ("GRAFFITTY_SERVER", "GRAFFITTY_INITIAL_PWD"):
                    os.environ.pop(key, None)
                tasks.dev(["--new-window"])
            build, app = run.call_args_list
            self.assertEqual(build.args, ("mise", "run", "dev:build"))
            self.assertEqual(app.args, (root / "custom target/debug/graffitty-gpui", "--new-window"))
            env = app.kwargs["env"]
            self.assertEqual(env["PATH"].split(os.pathsep)[0], str(root / "dist/bin"))
            self.assertEqual(env["GRAFFITTY_SERVER"], str(root / "dist/bin/gft"))
            self.assertEqual(env["GRAFFITTY_BIN"], str(root / "dist/bin/gft"))
            self.assertEqual(env["GRAFFITTY_INITIAL_PWD"], "/tmp/project")
            self.assertEqual(restart.call_args.args[0], str(root / "dist/bin/gft"))

    def test_mise_commands_do_not_require_a_unix_shell(self):
        config = tomllib.loads((tasks.ROOT / "mise.toml").read_text())
        for name, task in config["tasks"].items():
            with self.subTest(task=name):
                self.assertRegex(task.get("shell", "powershell"), "^powershell ?")
                self.assertNotIn("bash", task["run"])
                self.assertNotIn("python3", task["run"])
                self.assertEqual(task["dir"], "{{ config_root }}")

    def test_windows_core_stages_executables_from_cargo_target_directory(self):
        with tempfile.TemporaryDirectory(prefix="native tasks ") as name:
            root = Path(name)
            release = root / "custom target/release"
            release.mkdir(parents=True)
            (release / "gft.exe").write_bytes(b"cli")
            with (
                patch.object(tasks, "ROOT", root),
                patch.object(tasks, "SUFFIX", ".exe"),
                patch.object(tasks, "run") as run,
                patch.object(tasks, "target_directory", return_value=release.parent),
            ):
                tasks.build("core")
            self.assertFalse((root / "tools").exists())
            self.assertEqual(run.call_args_list[0].args, ("uv", "run", root / "tools/build_info.py"))
            run.assert_any_call(
                "cargo",
                "build",
                "--release",
                "--locked",
                "-p",
                "graffitty-cli",
                env=native_build_environment(),
            )
            # The server's filetree runtime is staged after the CLI.
            run.assert_called_with(sys.executable, root / "tools/build_filetree_runtime.py")
            self.assertEqual((root / "dist/bin/gft.exe").read_bytes(), b"cli")
            self.assertEqual((root / "dist/bin/gft-gui.cmd").read_bytes(), b'@"%~dp0gft.exe" gui %*\r\n')
            self.assertFalse((root / "dist/bin/gft-gui.exe").exists())
            self.assertFalse((root / "dist/bin/gft-server.exe").exists())

    @unittest.skipIf(os.name == "nt", "Windows prepares video through PowerShell")
    def test_posix_core_builds_pinned_video_before_cargo(self):
        with tempfile.TemporaryDirectory(prefix="native tasks ") as name:
            root = Path(name)
            release = root / "target/release"
            release.mkdir(parents=True)
            (release / "gft").write_bytes(b"cli")
            with (
                patch.object(tasks, "ROOT", root),
                patch.object(tasks, "SUFFIX", ""),
                patch.object(tasks, "run") as run,
                patch.object(tasks, "target_directory", return_value=release.parent),
            ):
                tasks.build("core")
            commands = [call.args[:2] for call in run.call_args_list]
            video = commands.index((sys.executable, root / "tools/build_chromium_video.py"))
            self.assertLess(video, commands.index(("cargo", "build")))

    def test_linux_video_build_uses_the_linux_recipe(self):
        target = "x86_64-unknown-linux-gnu"
        with (
            patch.object(build_chromium_video.subprocess, "check_output", return_value="host: x\n"),
            patch.object(build_chromium_video_linux, "build", return_value=Path("prefix")) as linux,
        ):
            self.assertEqual(build_chromium_video.build(target), Path("prefix"))
        linux.assert_called_once_with(
            build_chromium_video.ROOT, target, build_chromium_video.VERSION, build_chromium_video.SHA256
        )

    def test_unchanged_staging_does_not_replace_binary(self):
        with tempfile.TemporaryDirectory() as name:
            source, dest = Path(name) / "source", Path(name) / "dest"
            source.write_bytes(b"same")
            dest.write_bytes(b"same")
            with patch.object(tasks.tempfile, "mkstemp") as create:
                tasks.stage(source, dest)
            create.assert_not_called()

    def test_failed_build_does_not_stage(self):
        with (
            patch.object(
                tasks, "run", side_effect=subprocess.CalledProcessError(17, ["cargo"])
            ),
            patch.object(tasks, "stage") as stage,
        ):
            with self.assertRaises(subprocess.CalledProcessError):
                tasks.build("cli")
            stage.assert_not_called()

    def test_git_paths_keep_spaces_and_skip_deleted_files(self):
        with tempfile.TemporaryDirectory() as name:
            root = Path(name)
            (root / "space name.rs").touch()
            result = subprocess.CompletedProcess(
                [], 0, stdout=b"space name.rs\0deleted.rs\0"
            )
            with (
                patch.object(tasks, "ROOT", root),
                patch.object(tasks, "run", return_value=result),
            ):
                self.assertEqual(tasks.git_files("*.rs"), ["space name.rs"])

    def test_sdk_environment_override(self):
        with patch.dict(
            os.environ,
            {"ANDROID_HOME": "C:/SDK with spaces", "ANDROID_SDK_ROOT": "C:/other"},
        ):
            self.assertEqual(tasks.android_sdk(), Path("C:/SDK with spaces"))

    def test_failure_exit_code_is_preserved(self):
        with (
            patch.object(tasks.sys, "argv", ["mise_tasks.py", "core:build"]),
            patch.object(
                tasks, "build", side_effect=subprocess.CalledProcessError(23, ["cargo"])
            ),
        ):
            self.assertEqual(tasks.main(), 23)


if __name__ == "__main__":
    unittest.main()
