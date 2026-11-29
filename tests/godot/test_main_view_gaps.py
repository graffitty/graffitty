"""Main View keeps all four tiling gaps in Flat 3D, Flat 2D and world packs.

World packs come from GRAFFITTY_WORLD_PACKS: `.pck` paths separated by the
OS path separator, each next to its `<id>.json`. Without it only the flat
worlds run. GRAFFITTY_MAIN_VIEW_GAPS_OUT saves one screenshot per phase.
"""
import json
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


def _text(value) -> str:
    return value.decode(errors="replace") if isinstance(value, bytes) else (value or "")


def world_packs() -> list[Path]:
    return [Path(p) for p in os.environ.get("GRAFFITTY_WORLD_PACKS", "").split(os.pathsep) if p]


class MainViewGapsTests(unittest.TestCase):
    @unittest.skipUnless(shutil.which("godot") and sys.platform == "darwin", "Needs Godot with a GPU window")
    def test_flat_worlds_keep_main_view_gaps(self):
        for world in ("flat-3d", "flat-2d"):
            with self.subTest(world=world):
                self._gaps(world)

    @unittest.skipUnless(shutil.which("godot") and sys.platform == "darwin", "Needs Godot with a GPU window")
    @unittest.skipUnless(world_packs(), "Set GRAFFITTY_WORLD_PACKS to world .pck files")
    def test_world_packs_keep_main_view_gaps(self):
        for pack in world_packs():
            with self.subTest(world=pack.stem):
                manifest = pack.with_suffix(".json")
                self.assertTrue(pack.is_file() and manifest.is_file(), f"{pack} needs {manifest.name} beside it")
                # The smoke checks this id is the world that loaded.
                self._gaps(json.loads(manifest.read_text())["id"], pack)

    def _gaps(self, world: str, pack: Path | None = None):
        if pack is not None:
            # A loose source checkout would shadow the pack's own files.
            loose = ROOT / "frontends/godot/project/worlds" / world
            self.assertFalse(os.path.lexists(loose), f"{loose} shadows the pack under test; unlink it first")
        with tempfile.TemporaryDirectory(prefix="gft-gaps-", dir="/tmp") as temporary:
            directory = Path(temporary)
            env = {k: v for k, v in os.environ.items() if not k.startswith(("GRAFFITTY_", "GFT_", "CODEX_"))}
            for kind in ("CONFIG", "STATE", "CACHE", "DATA"):
                env[f"XDG_{kind}_HOME"] = str(directory / kind.lower())
            if pack is not None:
                # An isolated worlds folder holding only this pack, under its id.
                installed = directory / "data/graffitty/worlds" / world
                installed.mkdir(parents=True)
                for source in (pack, pack.with_suffix(".json")):
                    (installed / source.name).symlink_to(source.resolve())
            config = directory / "config/graffitty/client.toml"
            config.parent.mkdir(parents=True)
            config.write_text(f'[world]\npath="{world}"\n[power]\nenabled=false\n[effects]\nprofile="world"\n')
            out = os.environ.get("GRAFFITTY_MAIN_VIEW_GAPS_OUT", "")
            if out:
                out = str(Path(out) / world)
                Path(out).mkdir(parents=True, exist_ok=True)
            with PrivateServer(env, directory, "/bin/sh"):
                graphics = prepare_background(env, directory / "guard")
                graphics.remove("--disable-render-loop")
                try:
                    result = subprocess.run([os.environ.get("GODOT", "godot"), *graphics,
                                             "--path", str(ROOT / "frontends/godot/project"),
                                             "--script", "tests/main_view_gaps_smoke.gd", "--", f"--expect-world={world}",
                                             *([f"--out={out}"] if out else [])],
                                            env=env, capture_output=True, text=True, timeout=400)
                except subprocess.TimeoutExpired as timeout:
                    output = _text(timeout.stdout) + _text(timeout.stderr)
                    if out:
                        (Path(out) / "godot.log").write_text(output)
                    self.fail(f"Godot timed out\n--- full log ---\n{output}")
            output = result.stdout + result.stderr
            # The log first: a crash leaves it for inspection too.
            if out:
                (Path(out) / "godot.log").write_text(output)
            if exit_problem(result.returncode):
                self.fail(f"{exit_problem(result.returncode)}\n--- full log ---\n{output}")
            # The owner's reason for a refused layout edit comes with the failures.
            failed = [line for line in output.splitlines() if line.startswith(("FAIL ", "GAPS owner state", "GAPS layout edit rejected"))]
            self.assertFalse([line for line in failed if line.startswith("FAIL ")], "\n".join(failed) + "\n--- full log ---\n" + output)
            self.assertEqual(result.returncode, 0, output)
            self.assertNotIn("SCRIPT ERROR", output)
            self.assertIn("GAPS_DONE", output)
            self.assertFalse(background_failures(directory / "guard"))


if __name__ == "__main__":
    unittest.main()
