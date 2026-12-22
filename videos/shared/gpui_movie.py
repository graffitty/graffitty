"""Export a silent MP4 from a fixed-rate GPUI world flight recording."""
import json
import math
import sys
from fractions import Fraction
from pathlib import Path
import shutil
import subprocess
import tempfile


sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tools"))
from av1 import check_encoder, encoder_args, probe_av1


def check_landing(frames):
    """The GPUI recorder writes Live(0) through Live(12) after every switch."""
    tail = [f"Live({i})" for i in range(13)]
    if [frame["stage"] for frame in frames[-len(tail):]] != tail:
        raise ValueError("Incomplete live landing")
    moving = frames[:-len(tail)]
    if not moving or any(frame["stage"] != "Fly" for frame in moving):
        raise ValueError("Expected motion before landing")


def sequence(record):
    """Keep the last draw at time zero. Reject gaps rather than speeding up motion."""
    if record["clock"] != "simulated 60 Hz":
        raise ValueError("Movie export requires the simulated 60 Hz clock")
    names = []
    for index, frame in enumerate(record["frames"]):
        if frame["image"] is not None and frame["image"] != f"frame-{index:03}.png":
            raise ValueError(f"Expected flight capture {index}")
        ms = frame["sim_ms"]
        if ms is None:
            if names:
                raise ValueError("Missing clock during flight")
            continue
        if not math.isfinite(ms):
            raise ValueError("Invalid frame time")
        if ms == 0:
            if len(names) > 1:
                raise ValueError("Clock restarted during flight")
            names = [frame["image"]] if frame["image"] else []
            continue
        if not frame["image"]:
            raise ValueError(f"Missing image at {ms} ms")
        if not names or abs(ms - len(names) * 1000 / 60) > .001:
            raise ValueError(f"Missing or out-of-order draw at {ms} ms")
        names.append(frame["image"])
    if len(names) < 2:
        raise ValueError("No flight to export")
    check_landing(record["frames"][-len(names):])
    return names


def tab_sequence(record):
    """Keep the still and every timed draw of a complete Push/Pull capture."""
    frames = record["frames"]
    if record["simulated"] is not True:
        raise ValueError("Tab export requires a simulated clock")
    if not frames or frames[0]["stage"] != "Still" or frames[0]["ms"] is not None:
        raise ValueError("Missing initial still")
    check_landing(frames[1:])
    names = []
    for index, frame in enumerate(frames):
        name = frame["image"]
        if name != f"tab-{index:03}.png":
            raise ValueError(f"Expected tab capture {index}")
        ms = frame["ms"]
        if index and (ms is None or not math.isfinite(ms) or abs(ms - (index - 1) * 1000 / 60) > .001):
            raise ValueError(f"Invalid tab time at frame {index}")
        names.append(name)
    return names


def export(folder: Path, target: Path):
    names = sequence(json.loads((folder / "world-flight.json").read_text()))
    return encode(folder, target, names)


def encode(folder: Path, target: Path, names):
    """Replace a take only after decoding and checking its frame count and rate."""
    target.parent.mkdir(parents=True, exist_ok=True)
    command = [
        check_encoder(), "-loglevel", "error",
        "-f", "image2pipe", "-framerate", "60", "-c:v", "png", "-i", "pipe:0",
        "-an", "-vf", "pad=ceil(iw/2)*2:ceil(ih/2)*2", *encoder_args(),
    ]
    with tempfile.TemporaryDirectory(dir=target.parent) as scratch:
        output = Path(scratch) / target.name
        with subprocess.Popen([*command, str(output)], stdin=subprocess.PIPE) as encoder:
            for name in names:
                path = (folder / name).resolve()
                if path.parent != folder.resolve() or path.suffix != ".png":
                    raise ValueError("Expected a PNG inside the evidence directory")
                with path.open("rb") as source:
                    shutil.copyfileobj(source, encoder.stdin)
            encoder.stdin.close()
            if encoder.wait():
                raise subprocess.CalledProcessError(encoder.returncode, command)
        _, stream = probe_av1(output)
        if int(stream["nb_read_frames"]) != len(names) or Fraction(stream["avg_frame_rate"]) != 60:
            raise RuntimeError("Encoded video does not match the recorded frames")
        output.replace(target)
    return target
