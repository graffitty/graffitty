"""Exercise production `--record-script` + `--record-output` frame capture and manifest output.

    GRAFFITTY_TEST_GPUI=target/release/graffitty-gpui \
    GRAFFITTY_TEST_SERVER=target/release/gft \
    python3 tests/gpui/test_record_script_smoke.py
"""
import json
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
from checkpoint_server_only import PrivateServer, build_isolated_env  # noqa: E402

PNG_SIGNATURE = b"\x89PNG\r\n\x1a\n"


def png_dimensions(path: Path) -> tuple[int, int]:
    head = path.read_bytes()[:24]
    if len(head) < 24 or head[:8] != PNG_SIGNATURE or head[12:16] != b"IHDR":
        raise AssertionError(f"{path.name} is not a valid PNG")
    width, height = struct.unpack(">II", head[16:24])
    return width, height


@unittest.skipUnless(
    sys.platform == "darwin"
    and os.getenv("GRAFFITTY_TEST_GPUI")
    and os.getenv("GRAFFITTY_TEST_SERVER"),
    "set GRAFFITTY_TEST_GPUI and GRAFFITTY_TEST_SERVER to run the production record-script E2E",
)
class RecordScriptSmokeTests(unittest.TestCase):
    def _binary(self) -> Path:
        return Path(os.environ["GRAFFITTY_TEST_GPUI"]).expanduser().resolve(strict=True)

    def _write_script(self, path: Path) -> None:
        script = {
            "version": 1,
            "quit_on_finish": True,
            "steps": [
                {"type": "wait", "ms": 100},
                {"type": "capture_sequence", "frames": 5, "interval_ms": 20, "prefix": "seq"},
                {"type": "screenshot", "name": "end"},
            ],
        }
        path.write_text(json.dumps(script), encoding="utf-8")

    def test_record_script_gates_sequence_and_writes_manifest(self):
        binary = self._binary()
        with tempfile.TemporaryDirectory(prefix="gft-rec-", dir="/tmp") as tmp:
            root = Path(tmp).resolve()
            env = build_isolated_env(root, Path.home())
            script_path = root / "script.json"
            out_dir = root / "out"
            out_dir.mkdir()
            self._write_script(script_path)

            with PrivateServer(env, root, "/bin/sh"):
                run = subprocess.run(
                    [
                        str(binary),
                        f"--record-script={script_path}",
                        f"--record-output={out_dir}",
                    ],
                    env=env,
                    capture_output=True,
                    text=True,
                    timeout=60,
                    check=False,
                )

            self.assertEqual(run.returncode, 0, run.stdout + run.stderr)
            manifest_path = out_dir / "recording.json"
            self.assertTrue(manifest_path.is_file(), "recording.json manifest missing")
            manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
            self.assertEqual(manifest["version"], 1)
            self.assertEqual(manifest["status"], "ok")
            self.assertIsNone(manifest["error"])
            self.assertEqual(manifest["steps_total"], 3)
            self.assertEqual(manifest["steps_completed"], 3)

            expected_images = [f"seq-{i:06}.png" for i in range(5)] + ["end.png"]
            screenshots = manifest["screenshots"]
            self.assertEqual([entry["image"] for entry in screenshots], expected_images)
            elapsed = []
            for entry in screenshots:
                self.assertGreater(entry["width"], 0)
                self.assertGreater(entry["height"], 0)
                self.assertIsInstance(entry["elapsed_ms"], (int, float))
                elapsed.append(entry["elapsed_ms"])
                image_path = out_dir / entry["image"]
                self.assertTrue(image_path.is_file(), f"missing {entry['image']}")
                self.assertEqual(png_dimensions(image_path), (entry["width"], entry["height"]))
            self.assertGreaterEqual(elapsed[0], 100.0, f"initial wait did not gate first capture: {elapsed}")
            self.assertEqual(elapsed, sorted(elapsed), f"capture elapsed_ms must be monotonic: {elapsed}")
            self.assertGreaterEqual(
                elapsed[4] - elapsed[0],
                80.0,
                f"capture_sequence did not wait across frame intervals: {elapsed}",
            )
            self.assertGreaterEqual(manifest["elapsed_ms"], elapsed[-1])

            self.assertEqual(
                sorted(path.name for path in out_dir.iterdir()),
                sorted([*expected_images, "recording.json"]),
            )

    def test_record_script_refuses_preexisting_outputs_without_overwriting(self):
        binary = self._binary()
        for existing_name in ("end.png", "recording.json"):
            with self.subTest(existing=existing_name), tempfile.TemporaryDirectory(prefix="gft-rec-col-", dir="/tmp") as tmp:
                root = Path(tmp).resolve()
                env = build_isolated_env(root, Path.home())
                script_path = root / "script.json"
                out_dir = root / "out"
                out_dir.mkdir()
                self._write_script(script_path)
                existing = out_dir / existing_name
                existing.write_bytes(b"keep-existing")

                run = subprocess.run(
                    [
                        str(binary),
                        f"--record-script={script_path}",
                        f"--record-output={out_dir}",
                    ],
                    env=env,
                    capture_output=True,
                    text=True,
                    timeout=30,
                    check=False,
                )

                self.assertNotEqual(run.returncode, 0, "preexisting output must be refused")
                self.assertEqual(existing.read_bytes(), b"keep-existing")
                self.assertEqual([p.name for p in out_dir.iterdir()], [existing_name])


if __name__ == "__main__":
    unittest.main()
