"""Check the scripted capture launcher without a GPU, an app or a server.

    python3 tests/gpui/test_scripted_capture.py

The limits, owner check and completion record follow
frontends/gpui/src/terminal_bench/workspace/scripted_capture.rs. The movie
test runs only where FFmpeg has libsvtav1 and ffprobe exists.
"""
from pathlib import Path
import json
import os
import shutil
import struct
import sys
import tempfile
import types
import unittest
from unittest import mock
import zlib

ROOT = Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT / "videos/gpui/recording"), str(ROOT / "tools")]
import scripted

RUST = ROOT / "frontends/gpui/src/terminal_bench/workspace/scripted_capture.rs"


def png(width, height, rgb=(30, 40, 50)):
    """A real RGB PNG that FFmpeg can decode."""
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    row = b"\x00" + bytes(rgb) * width
    return (scripted.PNG_SIGNATURE + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(row * height)) + chunk(b"IEND", b""))


def write_frames(folder, count, size=(16, 8)):
    for name in scripted.frame_names(count):
        (folder / name).write_bytes(png(*size))


def actions(*pairs):
    return [{"frame": frame, "text": text} for frame, text in pairs]


def script(**override):
    value = {"frames": 3, "actions": actions((0, "echo hi\r"), (2, "日本"), (2, "\x1b[A"))}
    value.update(override)
    return json.dumps(value).encode()


def completion(parsed, pane=1, size=(16, 8), scale=2.0):
    return {
        "pane": pane, "workspace": "Scripted", "pixels_per_point": scale,
        "viewport": [size[0] / scale, size[1] / scale],
        "frames": parsed["frames"], "actions": len(parsed["actions"]),
        "clock": "simulated 60 Hz", "renderer": "wgpu",
        "records": [{"index": i, "image": name, "sim_ms": i * 1000 / 60, "inputs": inputs}
                    for i, (name, inputs) in enumerate(zip(scripted.frame_names(parsed["frames"]),
                                                           scripted.inputs_per_frame(parsed)))],
    }


class RustContractTests(unittest.TestCase):
    """The launcher's constants are the bench's, read from its source when present."""

    @unittest.skipUnless(RUST.is_file(), "scripted_capture.rs is not in this checkout")
    def test_limits_names_and_modes_match_the_bench(self):
        source = RUST.read_text()
        for line in ("const MAX_FRAMES: u32 = 3600;", "const MAX_SCRIPT_BYTES: u64 = 1 << 20;",
                     "const MAX_ACTIONS: usize = 3600;", "const MAX_ACTION_BYTES: usize = 4096;",
                     "const MAX_TOTAL_BYTES: usize = 64 * 1024;",
                     'pub(super) const ENV: &str = "GRAFFITTY_TEST_SCRIPTED_CAPTURE";',
                     'pub(super) const COMPLETION: &str = "scripted-capture.json";',
                     'format!("frame-{index:06}.png")', "RUN_TIMEOUT: Duration = Duration::from_secs(900);"):
            self.assertIn(line, source)
        self.assertEqual((scripted.MAX_FRAMES, scripted.MAX_SCRIPT_BYTES, scripted.MAX_ACTIONS,
                          scripted.MAX_ACTION_BYTES, scripted.MAX_TOTAL_BYTES),
                         (3600, 1 << 20, 3600, 4096, 64 * 1024))
        self.assertEqual((scripted.SCRIPT_ENV, scripted.COMPLETION), ("GRAFFITTY_TEST_SCRIPTED_CAPTURE", "scripted-capture.json"))
        self.assertGreater(scripted.APP_TIMEOUT, 900)
        modes = source.split("const OTHER_MODES")[1].split("];")[0]
        pulse = RUST.with_name("graph_pulse.rs").read_text().split("const ENV: &str = ", 1)[1].split(";", 1)[0]
        modes = modes.replace("super::graph_pulse::ENV", pulse)
        self.assertEqual(sorted(scripted.OTHER_MODES), sorted(name for name in modes.split('"')[1::2]))


class ScriptTests(unittest.TestCase):
    def test_a_valid_script_is_kept_exactly(self):
        self.assertEqual(scripted.parse_script(script()), json.loads(script()))
        self.assertEqual(scripted.parse_script(script(frames=3600, actions=[]))["frames"], 3600)
        self.assertEqual(scripted.inputs_per_frame(scripted.parse_script(script())), [1, 0, 2])

    def test_every_form_the_bench_refuses_is_refused_here(self):
        bad = [
            b"\xff",
            b"[]",
            script(frames=0),
            script(frames=3601),
            script(frames=True),
            script(frames=2.0),
            script(frames="3"),
            b'{"frames": 1e30, "actions": []}',
            b'{"frames": NaN, "actions": []}',
            script(actions={}),
            script(actions=actions((3, "x"))),
            script(actions=actions((-1, "x"))),
            script(actions=[{"frame": False, "text": "x"}]),
            script(actions=actions((1, "a"), (0, "b"))),
            script(actions=actions((0, ""))),
            script(actions=[{"frame": 0, "text": 1}]),
            script(actions=[{"frame": 0}]),
            script(actions=[{"frame": 0, "text": "x", "enter": True}]),
            json.dumps({"frames": 3, "actions": [], "fps": 30}).encode(),
            b'{"frames": 3, "frames": 4, "actions": []}',
            b'{"frames": 1, "actions": [{"frame": 0, "text": "\\ud800"}]}',
        ]
        for data in bad:
            with self.subTest(data=data[:80]), self.assertRaises(ValueError):
                scripted.parse_script(data)

    def test_text_sizes_and_counts_are_capped_like_the_bench(self):
        most = scripted.MAX_ACTION_BYTES
        self.assertTrue(scripted.parse_script(script(frames=1, actions=actions((0, "x" * most)))))
        # Bytes, not characters: 1366 three-byte characters exceed 4096 bytes.
        for text in ("x" * (most + 1), "日" * 1366):
            with self.subTest(length=len(text)), self.assertRaisesRegex(ValueError, "at most"):
                scripted.parse_script(script(frames=1, actions=actions((0, text))))
        many = actions(*[(frame, "x" * most) for frame in range(scripted.MAX_TOTAL_BYTES // most + 1)])
        with self.assertRaisesRegex(ValueError, "exceeds"):
            scripted.parse_script(script(frames=100, actions=many))
        with self.assertRaisesRegex(ValueError, "At most"):
            scripted.parse_script(script(frames=1, actions=actions(*[(0, "x")] * (scripted.MAX_ACTIONS + 1))))
        with self.assertRaisesRegex(ValueError, "larger"):
            scripted.parse_script(b" " * scripted.MAX_SCRIPT_BYTES + script())

    def test_an_oversized_file_is_refused_without_reading_it_all(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "big.json"
            path.write_bytes(script() + b" " * scripted.MAX_SCRIPT_BYTES)
            with self.assertRaisesRegex(ValueError, "larger"):
                scripted.load_script(path)


class FrameTests(unittest.TestCase):
    def test_names_count_from_zero_with_six_digits(self):
        self.assertEqual(scripted.frame_names(2), ["frame-000000.png", "frame-000001.png"])
        self.assertEqual(scripted.frame_names(3600)[-1], "frame-003599.png")

    def test_frames_must_be_complete_sequential_and_one_size(self):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            write_frames(folder, 3)
            (folder / scripted.COMPLETION).write_text("{}")
            self.assertEqual(scripted.check_frames(folder, 3), (16, 8))
            with self.assertRaisesRegex(ValueError, "Expected 4 frames"):
                scripted.check_frames(folder, 4)
            (folder / "frame-000003.png").write_bytes(png(16, 8))
            with self.assertRaisesRegex(ValueError, "unexpected"):
                scripted.check_frames(folder, 3)
            (folder / "frame-000003.png").write_bytes(png(18, 8))
            with self.assertRaisesRegex(ValueError, "differ in size"):
                scripted.check_frames(folder, 4)
            (folder / "frame-000003.png").write_bytes(b"not a png")
            with self.assertRaisesRegex(ValueError, "not a PNG"):
                scripted.check_frames(folder, 4)
            (folder / "frame-000003.png").write_bytes(png(0, 8))
            with self.assertRaisesRegex(ValueError, "no pixels"):
                scripted.check_frames(folder, 4)


class CompletionTests(unittest.TestCase):
    def test_the_record_must_describe_exactly_this_take(self):
        parsed = scripted.parse_script(script())
        good = completion(parsed)
        self.assertEqual(scripted.check_completion(good, parsed, 1, (16, 8)),
                         {"renderer": "wgpu", "pixels_per_point": 2.0, "viewport": [8.0, 4.0]})
        self.assertTrue(scripted.check_completion(good | {"pixels_per_point": 1.0, "viewport": [16.4, 8.0]},
                                                  parsed, 1, (16, 8)))

        def broken(**change):
            record = json.loads(json.dumps(good))
            for key, value in change.items():
                record[key] = value
            return record

        def frame(at, **change):
            record = broken()
            record["records"][at].update(change)
            return record

        cases = {
            "frames": broken(frames=4), "actions": broken(actions=2), "clock": broken(clock="real"),
            "pane": broken(pane=2), "bool pane": broken(pane=True), "renderer": broken(renderer="dx11"),
            "workspace": broken(workspace=None), "scale": broken(pixels_per_point=0),
            "viewport": broken(viewport=[8.0]), "size": broken(viewport=[9.0, 4.0]),
            "count": broken(records=good["records"][:2]), "index": frame(1, index=2),
            "image": frame(1, image="frame-1.png"), "inputs": frame(2, inputs=1),
            "time": frame(2, sim_ms=34.0), "extra": frame(0, typed="echo"),
            "not a record": [],
        }
        for name, record in cases.items():
            with self.subTest(name), self.assertRaises(ValueError):
                scripted.check_completion(record, parsed, 1, (16, 8))


def private_owner(folder, pid=4242, descriptor=None):
    """What PrivateServer leaves beside its descriptor."""
    folder.mkdir(parents=True, exist_ok=True)
    server = folder / "server.json"
    server.write_text(json.dumps({"pid": pid, "local": {"url": "local", "token": "t"}}))
    (folder / "owner.json").write_text(json.dumps({"pid": pid, "binary": "gft", "descriptor": str(descriptor or server)}))
    return server


class OwnerTests(unittest.TestCase):
    def test_only_the_private_server_this_run_started_is_accepted(self):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp).resolve()
            descriptor = private_owner(folder / "session-owner")
            env = {"GRAFFITTY_SERVER_DESCRIPTOR": str(descriptor), "XDG_STATE_HOME": str(folder / "state")}
            scripted.check_owner(descriptor, env, 4242)
            refused = {
                "no harness descriptor": ({}, 4242),
                "another descriptor": ({"GRAFFITTY_SERVER_DESCRIPTOR": str(folder / "other.json")}, 4242),
                "another server": ({}, 7),
                "another mode": ({"GRAFFITTY_TEST_WORLD_FLIGHT": "1"}, 4242),
            }
            for name, (change, pid) in refused.items():
                with self.subTest(name), self.assertRaises(RuntimeError):
                    base = {} if name == "no harness descriptor" else dict(env)
                    scripted.check_owner(descriptor, base | change, pid)
            # The descriptor a plain launch would use, here or for the user.
            default = private_owner(folder / "state/graffitty")
            with self.assertRaisesRegex(RuntimeError, "default"):
                scripted.check_owner(default, env | {"GRAFFITTY_SERVER_DESCRIPTOR": str(default)}, 4242)
            elsewhere = private_owner(folder / "elsewhere", descriptor=folder / "session-owner/server.json")
            with self.assertRaisesRegex(RuntimeError, "names"):
                scripted.check_owner(elsewhere, env | {"GRAFFITTY_SERVER_DESCRIPTOR": str(elsewhere)}, 4242)


class FakeServer:
    def __init__(self, env, directory, shell):
        self.env, self.directory, self.shell = env, directory / "session-owner", shell
        self.process = types.SimpleNamespace(pid=4242)

    def __enter__(self):
        self.descriptor = private_owner(self.directory)
        self.env["GRAFFITTY_SERVER_DESCRIPTOR"] = str(self.descriptor)
        FakeServer.started = self
        return self

    def __exit__(self, *_):
        return False


class FakeClient:
    panes = [{"id": 1}]

    def __init__(self, local, workspace, timeout):
        self.workspace = workspace
        self.topology = {"panes": FakeClient.panes}
        self.socket = mock.Mock()


def fake_checks():
    def isolated_env(folder):
        (folder / "config/graffitty").mkdir(parents=True)
        (folder / "config/graffitty/client.toml").write_text("")
        return {"HOME": str(folder / "home"), "XDG_STATE_HOME": str(folder / "state")}
    return types.SimpleNamespace(isolated_env=isolated_env, PrivateServer=FakeServer, PrivateClient=FakeClient,
                                 live_layout_hash=lambda: "same", LIVE_LAYOUT=Path("layout"))


class LaunchTests(unittest.TestCase):
    def setUp(self):
        FakeClient.panes = [{"id": 1}]
        self.enterContext(mock.patch.dict(sys.modules, {"screen_checks": fake_checks()}))

    def run_capture(self, evidence, frames=None, record=None, returncode=0):
        parsed = scripted.parse_script(script())
        seen = {}

        def app(command, env, timeout, **_):
            seen.update(command=command, env=env, timeout=timeout)
            folder = Path(env["GRAFFITTY_TEST_GRID_DIR"])
            write_frames(folder, parsed["frames"] if frames is None else frames)
            (folder / scripted.COMPLETION).write_text(json.dumps(completion(parsed) if record is None else record))
            if returncode:
                raise scripted.subprocess.CalledProcessError(returncode, command)
        with mock.patch.object(scripted.subprocess, "run", side_effect=app):
            summary = scripted.capture(Path("/gpui"), parsed, evidence)
        return summary, seen

    def test_the_bench_reads_a_private_copy_and_types_only_into_its_pty(self):
        with tempfile.TemporaryDirectory() as tmp:
            evidence = Path(tmp).resolve() / "take"
            summary, seen = self.run_capture(evidence)
            self.assertEqual(summary, {"frames": 3, "fps": 60, "width": 16, "height": 8, "actions": 3,
                                       "folder": "frames", "renderer": "wgpu", "pixels_per_point": 2.0,
                                       "viewport": [8.0, 4.0]})
            self.assertEqual(FakeServer.started.shell, "/bin/sh")
            self.assertEqual(seen["command"], ["/gpui", "--workspace=Scripted", "--bench-workspace",
                                               f"--session-connection={FakeServer.started.descriptor}"])
            self.assertGreater(seen["timeout"], 900)
            env = seen["env"]
            copy = Path(env["GRAFFITTY_TEST_SCRIPTED_CAPTURE"])
            frames = Path(env["GRAFFITTY_TEST_GRID_DIR"])
            self.assertTrue(copy.is_absolute() and frames.is_absolute())
            self.assertEqual((copy, frames), (evidence / "script.json", evidence / "frames"))
            self.assertEqual(env["GRAFFITTY_SERVER_DESCRIPTOR"], str(FakeServer.started.descriptor))
            self.assertFalse(set(env) & set(scripted.OTHER_MODES))
            self.assertEqual(json.loads(copy.read_text(encoding="utf-8")), json.loads(script()))
            self.assertEqual(evidence.stat().st_mode & 0o777, 0o700)
            self.assertEqual(frames.stat().st_mode & 0o777, 0o700)
            # The typed text reaches the bench only through the script file.
            for text in ("echo hi", "日本", "\x1b[A"):
                self.assertFalse(any(text in part for part in seen["command"]))
                self.assertFalse(any(text in value for value in env.values()))
            self.assertEqual(json.loads((evidence / "capture.json").read_text()), summary)

    def test_an_existing_evidence_folder_is_never_reused(self):
        with tempfile.TemporaryDirectory() as tmp:
            with mock.patch.object(scripted.subprocess, "run") as run, self.assertRaises(FileExistsError):
                scripted.capture(Path("/gpui"), scripted.parse_script(script()), Path(tmp))
            run.assert_not_called()
            self.assertEqual(list(Path(tmp).iterdir()), [])

    def test_a_short_take_a_wrong_record_a_failed_bench_or_a_second_pane_fails(self):
        with tempfile.TemporaryDirectory() as tmp:
            with self.assertRaisesRegex(ValueError, "Expected 3 frames"):
                self.run_capture(Path(tmp) / "short", frames=2)
            other = completion(scripted.parse_script(script()), pane=9)
            with self.assertRaisesRegex(ValueError, "pane"):
                self.run_capture(Path(tmp) / "pane", record=other)
            with self.assertRaisesRegex(RuntimeError, "app.log"):
                self.run_capture(Path(tmp) / "panic", returncode=101)
            FakeClient.panes = [{"id": 1}, {"id": 2}]
            with self.assertRaisesRegex(RuntimeError, "one empty shell"):
                self.run_capture(Path(tmp) / "two")

    def test_a_stray_bench_mode_stops_the_launch(self):
        for mode in scripted.OTHER_MODES:
            with self.subTest(mode=mode), tempfile.TemporaryDirectory() as tmp:
                checks = fake_checks()
                isolated = checks.isolated_env
                checks.isolated_env = lambda folder: isolated(folder) | {mode: "1"}
                with mock.patch.dict(sys.modules, {"screen_checks": checks}), \
                        mock.patch.object(scripted.subprocess, "run") as run, \
                        self.assertRaisesRegex(RuntimeError, "runs alone"):
                    scripted.capture(Path("/gpui"), scripted.parse_script(script()), Path(tmp) / "take")
                run.assert_not_called()


def has_encoder():
    try:
        from av1 import check_encoder
        check_encoder()
    except Exception:
        return False
    return shutil.which("ffprobe") is not None


class MovieTests(unittest.TestCase):
    @unittest.skipUnless(has_encoder(), "FFmpeg with libsvtav1 and ffprobe are required")
    def test_the_movie_has_every_frame_at_60_fps(self):
        with tempfile.TemporaryDirectory() as tmp:
            evidence = Path(tmp)
            (evidence / "frames").mkdir()
            write_frames(evidence / "frames", 5, (16, 8))
            self.assertEqual(scripted.encode_movie(evidence, 5), evidence / "capture.mp4")
            self.assertTrue((evidence / "capture.mp4").is_file())


@unittest.skipUnless(
    sys.platform == "darwin" and os.getenv("GRAFFITTY_TEST_CAPTURE_BIN")
    and os.getenv("GRAFFITTY_TEST_SERVER"),
    "set GRAFFITTY_TEST_CAPTURE_BIN and GRAFFITTY_TEST_SERVER for a real Mac GPU run",
)
class ScriptedPixels(unittest.TestCase):
    def test_input_changes_only_the_later_frames(self):
        from PIL import Image, ImageChops

        def frame(folder, index):
            with Image.open(folder / "frames" / f"frame-{index:06}.png") as image:
                return image.convert("RGB")

        binary = Path(os.environ["GRAFFITTY_TEST_CAPTURE_BIN"]).resolve(strict=True)
        for world in ("flat-2d", "flat-3d"):
            with self.subTest(world=world), tempfile.TemporaryDirectory() as tmp:
                control, typed = (Path(tmp).resolve() / name for name in ("control", "typed"))
                for folder, actions in ((control, []), (typed, [{"frame": 3, "text": "hello"}])):
                    scripted.capture(binary, {"frames": 18, "actions": actions}, folder, plugin=world)
                # The PTY can echo on any later frame. Never pin a one-frame latency.
                start = frame(control, 0)
                for index in (0, 1, 2, 17):
                    self.assertIsNone(ImageChops.difference(start, frame(control, index)).getbbox())
                for index in (0, 1, 2):
                    self.assertIsNone(ImageChops.difference(start, frame(typed, index)).getbbox())
                self.assertIsNotNone(ImageChops.difference(start, frame(typed, 17)).getbbox())


if __name__ == "__main__":
    unittest.main()
