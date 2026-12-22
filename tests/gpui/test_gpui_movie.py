"""Check the movie timeline and encoder failure handling without a GPU or FFmpeg."""
import os
from pathlib import Path
import shlex
import stat
import struct
import subprocess
import sys
import tempfile
import unittest
from unittest import mock
import zlib

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "videos/shared"))
import gpui_movie
from gpui_movie import sequence, tab_sequence


def take(*times):
    return {"clock": "simulated 60 Hz", "frames": [
        {"sim_ms": ms, "image": f"frame-{i:03}.png", "stage": "Fly"} for i, ms in enumerate(times)
    ]}


def land(record, first):
    start = len(record["frames"])
    record["frames"].extend(
        {"sim_ms": (first + i) * 1000 / 60, "image": f"frame-{start + i:03}.png", "stage": f"Live({i})"}
        for i in range(13)
    )
    return record


class MovieTests(unittest.TestCase):
    def test_only_final_zero_draw_starts_the_flight(self):
        recording = take(None, 0, 0, 0, 16.666666, 33.333333)
        recording["frames"][1]["image"] = None
        self.assertEqual(sequence(land(recording, 3))[:3], ["frame-003.png", "frame-004.png", "frame-005.png"])

    def test_exact_landing(self):
        frames = sequence(land(take(*(i * 1000 / 60 for i in range(126))), 126))
        self.assertEqual(len(frames), 139)
        self.assertEqual(frames[126], "frame-126.png")

    def test_image_reuse_cannot_hide_a_missing_draw(self):
        recording = land(take(0, 1000 / 60), 2)
        recording["frames"][1]["image"] = recording["frames"][0]["image"]
        with self.assertRaisesRegex(ValueError, "capture 1"):
            sequence(recording)

    def test_an_interrupted_landing_cannot_replace_a_complete_take(self):
        for index in range(1, 14):
            recording = land(take(0, 1000 / 60), 2)
            del recording["frames"][-index:]
            with self.subTest(missing=index), self.assertRaisesRegex(ValueError, "landing"):
                sequence(recording)

    def test_final_zero_draw_must_have_an_image(self):
        recording = land(take(0, 0, 1000 / 60), 2)
        recording["frames"][1]["image"] = None
        with self.assertRaises(ValueError):
            sequence(recording)

    def test_no_missing_duplicate_or_retimed_frames(self):
        for times in [(0,), (16.666666,), (0, 33.333333), (0, 16.666666, 16.666666), (0, 16.666666, 0)]:
            with self.subTest(times=times), self.assertRaises(ValueError):
                sequence(take(*times))

    def test_missing_last_frame_is_not_a_shorter_movie(self):
        recording = take(0, 16.666666, 33.333333)
        recording["frames"][-1]["image"] = None
        with self.assertRaises(ValueError):
            sequence(recording)

    def test_no_wall_clock_export(self):
        recording = take(0, 16.666666)
        recording["clock"] = "real"
        with self.assertRaises(ValueError):
            sequence(recording)

    def test_invalid_clock_cannot_hide_a_missing_final_frame(self):
        for ms in (None, float("nan"), float("inf"), 0):
            recording = take(0, 16.666666, ms)
            if ms == 0:
                recording["frames"][-1]["image"] = None
            with self.subTest(ms=ms), self.assertRaises(ValueError):
                sequence(recording)


def tab_take():
    return {"simulated": True, "frames": [
        {"image": f"tab-{i:03}.png", "stage": stage, "ms": ms}
        for i, (stage, ms) in enumerate([
            ("Still", None), ("Fly", 0), ("Fly", 16.666666),
            *((f"Live({i})", (i + 2) * 1000 / 60) for i in range(13)),
        ])
    ]}


class TabMovieTests(unittest.TestCase):
    def test_still_precedes_switch_request_by_one_frame(self):
        self.assertEqual(tab_sequence(tab_take()), [f"tab-{i:03}.png" for i in range(16)])

    def test_only_simulated_complete_takes(self):
        for key, value in [("simulated", False), ("frames", [])]:
            with self.subTest(key=key), self.assertRaises(ValueError):
                tab_sequence({**tab_take(), key: value})
        for index in [0, -1]:
            take = tab_take()
            take["frames"].pop(index)
            with self.assertRaises(ValueError):
                tab_sequence(take)

    def test_missing_or_duplicated_draws_are_rejected(self):
        for key, value in [("image", None), ("image", "tab-001.png"), ("ms", float("nan")),
                           ("ms", 0), ("ms", None), ("ms", 33.333333)]:
            take = tab_take()
            take["frames"][2][key] = value
            with self.subTest(key=key, value=value), self.assertRaises(ValueError):
                tab_sequence(take)


def _png_bytes(width=16, height=8, rgb=(30, 40, 50), extra_text=b""):
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)

    row = b"\x00" + bytes(rgb) * width
    parts = [
        b"\x89PNG\r\n\x1a\n",
        chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)),
    ]
    if extra_text:
        parts.append(chunk(b"tEXt", b"pad\x00" + extra_text))
    parts.append(chunk(b"IDAT", zlib.compress(row * height)))
    parts.append(chunk(b"IEND", b""))
    return b"".join(parts)


def _write_stub_encoder(directory: Path, name: str, python_body: str) -> Path:
    script = directory / f"{name}.py"
    script.write_text(python_body, encoding="utf-8")
    launcher = directory / name
    launcher.write_text(
        f"#!/bin/sh\nexec {shlex.quote(sys.executable)} {shlex.quote(str(script))} \"$@\"\n",
        encoding="utf-8",
    )
    launcher.chmod(launcher.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
    return launcher


@unittest.skipIf(os.name == "nt", "Stub encoder uses a POSIX shell launcher")
class EncodeFailureTests(unittest.TestCase):
    def _write_frames(self, folder: Path, count: int = 3, extra_text: bytes = b"") -> list[str]:
        names = [f"frame-{i:03}.png" for i in range(count)]
        payload = _png_bytes(extra_text=extra_text)
        for name in names:
            (folder / name).write_bytes(payload)
        return names

    def test_encoder_failure_does_not_publish_partial_video(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            frames = root / "frames"
            frames.mkdir()
            names = self._write_frames(frames)
            stub = _write_stub_encoder(
                root,
                "fail_encoder",
                "import pathlib, sys\n"
                "sys.stdin.buffer.read()\n"
                "pathlib.Path(sys.argv[-1]).write_bytes(b'partial-av1-output')\n"
                "sys.exit(1)\n",
            )
            with mock.patch.object(gpui_movie, "check_encoder", return_value=str(stub)):
                fresh_dir = root / "fresh"
                fresh_target = fresh_dir / "capture.mp4"
                with self.subTest("fresh target"):
                    with self.assertRaises(subprocess.CalledProcessError):
                        gpui_movie.encode(frames, fresh_target, names)
                    self.assertFalse(fresh_target.exists())
                    self.assertEqual(list(fresh_dir.iterdir()), [])

                existing_dir = root / "existing"
                existing_dir.mkdir()
                existing_target = existing_dir / "capture.mp4"
                existing_target.write_bytes(b"previous-good-mp4")
                with self.subTest("existing target preserved"):
                    with self.assertRaises(subprocess.CalledProcessError):
                        gpui_movie.encode(frames, existing_target, names)
                    self.assertEqual(existing_target.read_bytes(), b"previous-good-mp4")
                    self.assertEqual(list(existing_dir.iterdir()), [existing_target])

    def test_early_encoder_exit_cleans_scratch_and_preserves_target(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            frames = root / "frames"
            frames.mkdir()
            # Exceed the OS pipe buffer so an immediate exit triggers SIGPIPE/BrokenPipeError.
            names = self._write_frames(frames, count=4, extra_text=b"x" * (256 * 1024))
            stub = _write_stub_encoder(root, "instant_fail", "import sys\nsys.exit(1)\n")
            out_dir = root / "out"
            target = out_dir / "capture.mp4"
            with mock.patch.object(gpui_movie, "check_encoder", return_value=str(stub)):
                with self.subTest("fresh target"):
                    with self.assertRaises((BrokenPipeError, subprocess.CalledProcessError)):
                        gpui_movie.encode(frames, target, names)
                    self.assertFalse(target.exists())
                    self.assertEqual(list(out_dir.iterdir()), [])

                existing_dir = root / "existing"
                existing_dir.mkdir()
                existing_target = existing_dir / "capture.mp4"
                existing_target.write_bytes(b"previous-good-mp4")
                with self.subTest("existing target preserved"):
                    with self.assertRaises((BrokenPipeError, subprocess.CalledProcessError)):
                        gpui_movie.encode(frames, existing_target, names)
                    self.assertEqual(existing_target.read_bytes(), b"previous-good-mp4")
                    self.assertEqual(list(existing_dir.iterdir()), [existing_target])

    def test_probe_mismatch_does_not_publish_or_overwrite_target(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            frames = root / "frames"
            frames.mkdir()
            names = self._write_frames(frames, count=3)
            stub = _write_stub_encoder(
                root,
                "ok_encoder",
                "import pathlib, sys\n"
                "sys.stdin.buffer.read()\n"
                "pathlib.Path(sys.argv[-1]).write_bytes(b'new-encoded-bytes')\n",
            )
            cases = (
                ("short_frame_count", {"nb_read_frames": "2", "avg_frame_rate": "60/1"}),
                ("wrong_frame_rate", {"nb_read_frames": "3", "avg_frame_rate": "30/1"}),
            )
            for label, stream in cases:
                with self.subTest(label=label):
                    fresh_dir = root / f"fresh-{label}"
                    fresh_target = fresh_dir / "capture.mp4"
                    with (
                        mock.patch.object(gpui_movie, "check_encoder", return_value=str(stub)),
                        mock.patch.object(gpui_movie, "probe_av1", return_value=({}, stream)),
                    ):
                        with self.assertRaises(RuntimeError):
                            gpui_movie.encode(frames, fresh_target, names)
                    self.assertFalse(fresh_target.exists())
                    self.assertEqual(list(fresh_dir.iterdir()), [])

                    keep_dir = root / f"keep-{label}"
                    keep_dir.mkdir()
                    keep_target = keep_dir / "capture.mp4"
                    keep_target.write_bytes(b"original-video")
                    with (
                        mock.patch.object(gpui_movie, "check_encoder", return_value=str(stub)),
                        mock.patch.object(gpui_movie, "probe_av1", return_value=({}, stream)),
                    ):
                        with self.assertRaises(RuntimeError):
                            gpui_movie.encode(frames, keep_target, names)
                    self.assertEqual(keep_target.read_bytes(), b"original-video")
                    self.assertEqual(list(keep_dir.iterdir()), [keep_target])

    def test_invalid_frame_path_is_rejected_without_publishing(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            frames = root / "frames"
            frames.mkdir()
            (root / "escape.png").write_bytes(_png_bytes())
            (frames / "frame-000.txt").write_bytes(_png_bytes())
            stub = _write_stub_encoder(root, "drain_encoder", "import sys\nsys.stdin.buffer.read()\n")
            for bad_name in ("../escape.png", "frame-000.txt"):
                with self.subTest(bad_name=bad_name):
                    out_dir = root / f"out-{bad_name.replace('/', '_').replace('.', '_')}"
                    target = out_dir / "capture.mp4"
                    with mock.patch.object(gpui_movie, "check_encoder", return_value=str(stub)):
                        with self.assertRaises(ValueError):
                            gpui_movie.encode(frames, target, [bad_name])
                    self.assertFalse(target.exists())
                    self.assertEqual(list(out_dir.iterdir()), [])


if __name__ == "__main__":
    unittest.main()
