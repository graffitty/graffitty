"""A live window switches to scene-only world packs and keeps its workspace and shell."""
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


class WorldPackSwitchTests(unittest.TestCase):
    @unittest.skipUnless(shutil.which("godot") and sys.platform == "darwin", "Needs Godot with a GPU window")
    def test_scene_only_packs_keep_workspace_and_shell(self):
        with tempfile.TemporaryDirectory(prefix="gft-packs-", dir="/tmp") as temporary:
            directory = Path(temporary)
            env = {k: v for k, v in os.environ.items() if not k.startswith(("GRAFFITTY_", "GFT_", "CODEX_"))}
            for kind in ("CONFIG", "STATE", "CACHE", "DATA"):
                env[f"XDG_{kind}_HOME"] = str(directory / kind.lower())
            config = directory / "config/graffitty/client.toml"
            config.parent.mkdir(parents=True)
            config.write_text('[world]\npath="flat-3d"\n[power]\nenabled=false\n')
            # A loose source checkout would shadow the packs' own files.
            for world in ("starter-kit-packed", "custom-kit-packed", "stale-kit-packed"):
                loose = ROOT / "frontends/godot/project/worlds" / world
                self.assertFalse(os.path.lexists(loose), f"{loose} shadows a pack under test; remove it first")
            with PrivateServer(env, directory, "/bin/sh"):
                graphics = prepare_background(env, directory / "guard")
                graphics.remove("--disable-render-loop")
                try:
                    result = subprocess.run([os.environ.get("GODOT", "godot"), *graphics,
                                             "--path", str(ROOT / "frontends/godot/project"),
                                             "--script", "tests/world_pack_switch_smoke.gd"],
                                            env=env, capture_output=True, text=True, timeout=200)
                except subprocess.TimeoutExpired as timeout:
                    text = lambda v: v.decode(errors="replace") if isinstance(v, bytes) else (v or "")
                    self.fail(f"Godot timed out\n--- full log ---\n{text(timeout.stdout)}{text(timeout.stderr)}")
            output = result.stdout + result.stderr
            if exit_problem(result.returncode):
                self.fail(f"{exit_problem(result.returncode)}\n--- full log ---\n{output}")
            failed = [line for line in output.splitlines() if line.startswith("FAIL ")]
            self.assertFalse(failed, "\n".join(failed) + "\n--- full log ---\n" + output)
            self.assertEqual(result.returncode, 0, output)
            # Only the stale pack's own parse errors are expected.
            stale = ("Parse Error: The member \"asset_directory\" already exists in parent class",)
            errors = [line for line in output.splitlines() if line.startswith("SCRIPT ERROR") and not any(s in line for s in stale)]
            self.assertFalse(errors, "\n".join(errors) + "\n--- full log ---\n" + output)
            self.assertIn("rebuild this world pack for this Graffitty version", output)
            self.assertIn("WORLD_PACK_SWITCH_DONE", output)
            self.assertFalse(background_failures(directory / "guard"))


if __name__ == "__main__":
    unittest.main()
