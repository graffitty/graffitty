"""Cmd+B in Main View slides the owner's terminal without a jump.

Runs frontends/godot/project/tests/sidebar_toggle_jump_smoke.gd against a
private server in Flat 3D and Flat 2D. Every drawn frame must keep the
terminal's 100 px within 1 px, and its top-left corner must move one way
with no jump. The log lists every frame (`SIDEBAR <hide|show> <frame> ...
pane= scale=`); GRAFFITTY_SIDEBAR_JUMP_OUT saves it, also on a timeout.
GRAFFITTY_SIDEBAR_JUMP_FPS (1 to 240) caps the app's frame rate.
"""
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT / "tests/support")]
from e2e_server import PrivateServer
from e2e_background import prepare_background, background_failures, exit_problem


TIMEOUT = 300


def frame_cap() -> int | None:
    """GRAFFITTY_SIDEBAR_JUMP_FPS: an explicit frame cap, 1 to 240, or None.

    The app sets Engine.max_fps from [window] max_fps and inactive_max_fps,
    overriding Godot's --max-fps, so the cap goes in the isolated config.
    """
    value = os.environ.get("GRAFFITTY_SIDEBAR_JUMP_FPS", "").strip()
    if not value:
        return None
    if not value.isdigit() or not 1 <= int(value) <= 240:
        raise ValueError(f"GRAFFITTY_SIDEBAR_JUMP_FPS must be an integer from 1 to 240, not {value!r}")
    return int(value)


def text(value) -> str:
    """Output captured before a timeout: bytes, str or None."""
    if value is None:
        return ""
    return value.decode(errors="replace") if isinstance(value, bytes) else value


NEEDS_GODOT = unittest.skipUnless(shutil.which("godot") and sys.platform == "darwin", "Needs Godot with a GPU window")


class SidebarSmokeRun:
    """Runs one sidebar smoke script per world; mixed into a TestCase.

    SCRIPT: the smoke script; DONE: the line it prints when it finished;
    LOG: the saved log's name suffix (GRAFFITTY_SIDEBAR_JUMP_OUT/<world><LOG>.log).
    """
    SCRIPT = "tests/sidebar_toggle_jump_smoke.gd"
    DONE = "SIDEBAR_JUMP_DONE"
    LOG = ""

    def _toggle(self, world: str):
        with tempfile.TemporaryDirectory(prefix="gft-sidebar-", dir="/tmp") as temporary:
            directory = Path(temporary)
            env = {k: v for k, v in os.environ.items() if not k.startswith(("GRAFFITTY_", "GFT_", "CODEX_"))}
            for kind in ("CONFIG", "STATE", "CACHE", "DATA"):
                env[f"XDG_{kind}_HOME"] = str(directory / kind.lower())
            config = directory / "config/graffitty/client.toml"
            config.parent.mkdir(parents=True)
            fps = frame_cap()
            window = f"[window]\nmax_fps={fps}\ninactive_max_fps={fps}\n" if fps else ""
            config.write_text(f'[world]\npath="{world}"\n[power]\nenabled=false\n[effects]\nprofile="world"\n{window}')
            with PrivateServer(env, directory, "/bin/sh"):
                # The smoke test draws each frame itself (force_draw), so the
                # guard keeps the render loop disabled.
                graphics = prepare_background(env, directory / "guard")
                command = [os.environ.get("GODOT", "godot"), *graphics,
                           "--path", str(ROOT / "frontends/godot/project"),
                           "--script", self.SCRIPT, "--", f"--expect-world={world}"]
                try:
                    result = subprocess.run(command, env=env, capture_output=True, text=True, timeout=TIMEOUT)
                except subprocess.TimeoutExpired as timeout:
                    output = text(timeout.stdout) + text(timeout.stderr)
                    self._save(world, output)
                    self.fail(f"Timed out after {TIMEOUT} s\n--- log so far ---\n{output}")
            output = result.stdout + result.stderr
            self._save(world, output)
            if exit_problem(result.returncode):
                self.fail(f"{exit_problem(result.returncode)}\n--- full log ---\n{output}")
            failed = [line for line in output.splitlines() if line.startswith("FAIL ")]
            self.assertFalse(failed, "\n".join(failed) + "\n--- full log ---\n" + output)
            self.assertEqual(result.returncode, 0, output)
            self.assertNotIn("SCRIPT ERROR", output)
            self.assertIn(self.DONE, output)
            if fps:
                self.assertIn(f"SIDEBAR_FPS max_fps={fps} ", output, "the config's frame cap reaches Engine.max_fps")
            self.assertFalse(background_failures(directory / "guard"))

    def _save(self, world: str, output: str):
        out = os.environ.get("GRAFFITTY_SIDEBAR_JUMP_OUT", "")
        if out:
            Path(out).mkdir(parents=True, exist_ok=True)
            (Path(out) / f"{world}{self.LOG}.log").write_text(output)


class SidebarToggleJumpTests(SidebarSmokeRun, unittest.TestCase):
    @NEEDS_GODOT
    def test_cmd_b_moves_main_view_once(self):
        for world in ("flat-3d", "flat-2d"):
            with self.subTest(world=world):
                self._toggle(world)


if __name__ == "__main__":
    unittest.main()
