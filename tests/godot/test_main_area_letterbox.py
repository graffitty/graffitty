"""A 3D world keeps the whole letterboxed Main View when another client resizes it."""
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


class MainAreaLetterboxTests(unittest.TestCase):
    @unittest.skipUnless(shutil.which("godot") and sys.platform == "darwin", "Needs Godot with a GPU window")
    def test_sheet_refits_when_another_client_claims_main(self):
        for world in os.environ.get("GRAFFITTY_LETTERBOX_WORLDS", "flat-3d,flat-2d").split(","):
            with self.subTest(world=world):
                self._letterbox(world)

    def _letterbox(self, world):
        with tempfile.TemporaryDirectory(prefix="gft-letterbox-", dir="/tmp") as temporary:
            directory = Path(temporary)
            env = {k: v for k, v in os.environ.items() if not k.startswith(("GRAFFITTY_", "GFT_", "CODEX_"))}
            for kind in ("CONFIG", "STATE", "CACHE", "DATA"):
                env[f"XDG_{kind}_HOME"] = str(directory / kind.lower())
            config = directory / "config/graffitty/client.toml"
            config.parent.mkdir(parents=True)
            config.write_text(f'[world]\npath="{world}"\n[power]\nenabled=false\n[effects]\nprofile="world"\n')
            out = os.environ.get("GRAFFITTY_LETTERBOX_OUT", "")
            with PrivateServer(env, directory, "/bin/sh"):
                graphics = prepare_background(env, directory / "guard")
                graphics.remove("--disable-render-loop")
                try:
                    result = subprocess.run([os.environ.get("GODOT", "godot"), *graphics,
                                             "--path", str(ROOT / "frontends/godot/project"),
                                             "--script", "tests/main_area_letterbox_smoke.gd", "--",
                                             *([f"--out={out}"] if out else [])],
                                            env=env, capture_output=True, text=True, timeout=150)
                except subprocess.TimeoutExpired as timeout:
                    text = lambda v: v.decode(errors="replace") if isinstance(v, bytes) else (v or "")
                    self.fail(f"Godot timed out\n--- full log ---\n{text(timeout.stdout)}{text(timeout.stderr)}")
            output = result.stdout + result.stderr
            if exit_problem(result.returncode):
                self.fail(f"{exit_problem(result.returncode)}\n--- full log ---\n{output}")
            self.assertEqual(result.returncode, 0, output)
            self.assertNotIn("FAIL ", output)
            self.assertNotIn("SCRIPT ERROR", output)
            expected = {"flat-3d": "LETTERBOX world 3D sheet", "flat-2d": "LETTERBOX world 2D surface"}
            self.assertIn(expected.get(world, "LETTERBOX world "), output)
            self.assertIn("LETTERBOX_DONE", output)
            self.assertFalse(background_failures(directory / "guard"))


if __name__ == "__main__":
    unittest.main()
