"""Check a dark UI-09 iPad recording for black frames and brief page flashes.

Start and finish in a lit workspace. Tap Back, wait for the dark server list,
then tap Start and wait for the workspace. Keep each page still for a second.
Use the default dark theme and a workspace brighter than the server list.
"""

import argparse
import subprocess
from itertools import groupby
from pathlib import Path


LIST_MAX = 28
WORKSPACE_MIN = 40


def judge(levels, trips):
    if trips < 1:
        raise ValueError("record at least one round trip")
    black = [i for i, level in enumerate(levels) if level < 4]
    if black:
        raise ValueError(f"{len(black)} black frames, first indices {black[:20]}")
    runs = []
    start = 0
    for page, frames in groupby(
        "list" if 21 < level < LIST_MAX else "workspace" if level > WORKSPACE_MIN else None
        for level in levels
    ):
        count = sum(1 for _ in frames)
        runs.append((page, start, count))
        start += count
    settled = (page for page, _, count in runs if page and count >= 3)
    pages = [page for page, _ in groupby(settled)]
    if pages != ["workspace"] + ["list", "workspace"] * trips:
        raise ValueError(f"cannot judge {trips} round trips, observed {pages}")
    # A brief return to the other page must be surrounded by settled frames.
    # Intermediate slide shades alone are insufficient evidence.
    for before, (page, start, count), after in zip(runs, runs[1:], runs[2:]):
        if page and count < 3 and before[0] and before[0] == after[0] and min(before[2], after[2]) >= 3:
            raise ValueError(f"possible {page} flash at frame {start} (length {count})")
    # A stale page can also flash between two intermediate shades. Require
    # a reversal at least as large as the gap between the two page bands.
    gap = WORKSPACE_MIN - LIST_MAX
    strongest = (0, 0, 0)
    for i in range(1, len(levels) - 1):
        for width in (1, 2):
            if i + width >= len(levels):
                break
            left, right = levels[i - 1], levels[i + width]
            burst = levels[i:i + width]
            change = max(min(burst) - max(left, right), min(left, right) - max(burst))
            if change > strongest[0]:
                strongest = (change, i, width)
    change, start, width = strongest
    if change >= gap:
        raise ValueError(f"possible brightness flash at frame {start} (length {width})")
    return f"{len(levels)} frames, {trips} round trips, minimum luma {min(levels):.2f}"


def measure(path):
    count = int(
        subprocess.check_output(
            [
                "ffprobe",
                "-v",
                "error",
                "-select_streams",
                "v:0",
                "-show_entries",
                "stream=nb_frames",
                "-of",
                "csv=p=0",
                path,
            ]
        )
    )
    # Preserve one sample per encoded frame even when simulator timestamps vary.
    command = [
        "ffmpeg",
        "-v",
        "error",
        "-xerror",
        "-i",
        path,
        "-map",
        "0:v:0",
        "-vf",
        "scale=208:302,crop=208:282:0:10,settb=1/60,setpts=N",
        "-enc_time_base",
        "1/60",
        "-pix_fmt",
        "gray",
        "-fps_mode",
        "passthrough",
        "-f",
        "rawvideo",
        "-",
    ]
    size = 208 * 282
    levels = []
    with subprocess.Popen(command, stdout=subprocess.PIPE) as decoder:
        while frame := decoder.stdout.read(size):
            if len(frame) != size:
                raise ValueError("partial video frame")
            levels.append(sum(frame) / size)
        if decoder.wait():
            raise ValueError("video decoding failed")
    if len(levels) != count:
        raise ValueError(f"incomplete decode, expected {count} frames")
    return levels


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("video", type=Path)
    parser.add_argument("--trips", type=int, required=True)
    args = parser.parse_args()
    try:
        print(judge(measure(args.video), args.trips))
    except ValueError as error:
        parser.exit(1, f"{error}\n")
