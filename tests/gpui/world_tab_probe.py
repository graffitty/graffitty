"""Check a GPUI Push/Pull tab switch within one authored-world session.

Run with the release macos-wgpu,terminal-bench binary and release gft.
    uv run --no-project --with websocket-client --with pillow --with numpy python \
        tests/gpui/world_tab_probe.py --plugin=/absolute/path/bistro --evidence /tmp/tab-trial

The hidden window starts the outgoing tab at an off-centre zoom and switches
to a fitted tab. The camera must stay put while the first terminal frame
binds. Captures and world-tab.json stay outside the repository. Use --reverse
to pull back or --clock real to include GPU readback time between frames.
Add --mobile-materials (8 GiB, retained) or --streamed-materials (4 GiB,
streamed) for a phone's memory policy: either way the session keeps one mesh
load, since a tab switch within a session keeps its world place.
"""

import argparse
import json
import math
import os
from pathlib import Path
import subprocess
import time

import numpy as np

import world_flight_probe as flight

checks = flight.checks


def prepare(local, reverse):
    first, second = (
        (flight.CYAN, flight.MAGENTA) if reverse else (flight.MAGENTA, flight.CYAN)
    )
    flight.prepare(local, "Alpha", flight.fill(first))
    client = checks.PrivateClient(local, "Alpha", timeout=30)
    try:
        original = client.topology["panes"][0]["id"]
        reply = client.action("create", original, kind="tab")
        if "created" not in reply:
            raise RuntimeError(reply)
    finally:
        client.socket.close()

    client = checks.PrivateClient(local, "Alpha", timeout=30)
    try:
        (new,) = [pane for pane in client.topology["panes"] if pane["id"] != original]
        state = client.topology["workspace_state"]
        tab = state["layout"]["tabs"][str(new["tab"])]
        tab.update(enabled=False, physics=False)
        (window,) = tab["windows"]
        window["rect"] = flight.PANE
        edit = dict(
            op="tab", tab=new["tab"], layout=tab, settings=dict(area=checks.AREA)
        )
        pane = new["id"]
        reply = client.action(
            "workspace_edit", pane, expected_revision=state["revision"], edit=edit
        )
        if "error" in reply:
            raise RuntimeError(reply)
        reply = client.action(
            "rpc",
            pane,
            method="pane.send",
            params=dict(target=f"t{pane}", text=flight.fill(second), enter=True),
        )
        if "error" in reply:
            raise RuntimeError(reply)
    finally:
        client.socket.close()


def run(args, folder):
    folder.mkdir(parents=True, exist_ok=False)
    env = checks.isolated_env(folder)
    flight.materials_env(env, mobile_materials=args.mobile_materials, streamed_materials=args.streamed_materials)
    env.update(
        GRAFFITTY_TEST_WORLD_FLIGHT="1",
        GRAFFITTY_TEST_GRID_DIR=str(folder),
        GRAFFITTY_TEST_WORLD_FLIGHT_CLOCK=args.clock,
        GRAFFITTY_TEST_WORLD_TAB_ZOOM=str(args.zoom),
    )
    if args.reverse:
        env["GRAFFITTY_TEST_WORLD_TAB_REVERSE"] = "1"
    with (folder / "config/graffitty/client.toml").open("a") as config:
        config.write(flight.client_config(args.plugin.name, args.render_scale, weather=not args.no_weather))
    with checks.PrivateServer(env, folder, "/bin/sh") as private:
        prepare(json.loads(private.descriptor.read_text())["local"], args.reverse)
        time.sleep(1)
        with (folder / "app.log").open("w") as log:
            subprocess.run(
                [
                    str(args.gpui.resolve()),
                    "--workspace=Alpha",
                    f"--plugin={args.plugin}",
                    "--bench-workspace",
                    f"--session-connection={private.descriptor}",
                ],
                env=env,
                timeout=240,
                stdout=log,
                stderr=subprocess.STDOUT,
                check=True,
            )


def check_clock(frames, simulated):
    """Require one uninterrupted Push/Pull clock from the hold through landing."""
    start = previous_ms = None
    landed = False
    previous_phase = 0.0
    for i, frame in enumerate(frames[1:], 1):
        ms, phase = frame["ms"], frame["phase"]
        if ms is None or not math.isfinite(ms) or (previous_ms is not None and ms <= previous_ms):
            raise RuntimeError(f"invalid tab clock at frame {i}")
        previous_ms = ms
        if simulated and abs(ms - (i - 1) * 1000 / 60) > 0.001:
            raise RuntimeError(f"missing 60 Hz draw at frame {i}")
        if frame["waiting"]:
            if start is not None or phase != 0 or (simulated and ms >= 1999.999):
                raise RuntimeError(f"invalid transition hold at frame {i}")
            continue
        if phase is None:
            if start is None or (simulated and ms - start < 419.999):
                raise RuntimeError(f"early cut to the live tab at frame {i}")
            landed = True
            continue
        if landed or not previous_phase <= phase <= 1.000001:
            raise RuntimeError(f"Push/Pull restarted or reversed at frame {i}")
        previous_phase = phase
        if start is None:
            start = ms
        # Real draws can start between readbacks. Only the simulated clock
        # exposes every draw of the 420 ms quintic zoom.
        if simulated:
            # The draw crossing the deadline clears the departure before paint.
            if ms - start >= 419.999:
                raise RuntimeError(f"late handoff to the live tab at frame {i}")
            t = (ms - start) / 420
            expected = t**3 * (10 + t * (6 * t - 15))
            if abs(phase - expected) > 0.00001:
                raise RuntimeError(f"Push/Pull phase jumped at frame {i}")
    if not landed:
        raise RuntimeError("missing live tab handoff")


def check_visibility(frames, counts, *, simulated=False):
    """Check every draw, including the wait for terminal output and live handoff."""
    # In both directions at least one terminal covers over 70% of its
    # endpoint marker in the recorded trials. Allow for lighting and zoom.
    departing = counts[0][0]
    # A blank last draw must not lower its own reference. Use the strongest
    # live marker after landing, excluding the pre-switch frame.
    arriving = max(
        cyan for frame, (_, cyan) in zip(frames[1:], counts[1:], strict=True)
        if frame["phase"] is None
    )
    if min(departing, arriving) < 1000:
        raise RuntimeError("missing endpoint terminal marker")
    # Keep the two original nearest-phase checks on fixed-rate recordings.
    # Real readbacks can skip both points while the GPU is busy.
    early, late = 0.2, 0.8
    if simulated:
        moving = [f["phase"] for f in frames if f["phase"] is not None and 0 < f["phase"] < 1]
        early = max(early, min(moving, key=lambda phase: abs(phase - early)))
        late = min(late, min(moving, key=lambda phase: abs(phase - late)))
    for i, (frame, (magenta, cyan)) in enumerate(zip(frames, counts, strict=True)):
        phase = frame["phase"]
        if phase is None:
            phase = 0 if i == 0 else 1
        outgoing = phase < late and magenta >= max(1000, departing / 3)
        incoming = phase > early and cyan >= max(1000, arriving / 3)
        if not (outgoing or incoming):
            raise RuntimeError(f"terminal disappeared in {frame['image']}")


def verify(folder, mobile_materials=False, streamed_materials=False):
    if mobile_materials and streamed_materials:
        raise ValueError("choose mobile or streamed materials, not both")
    trial = json.loads((folder / "world-tab.json").read_text())
    frames = trial["frames"]
    check_clock(frames, trial["simulated"])
    if mobile_materials:
        flight.check_retention(frames)
    if streamed_materials:
        # The session anchors the place, so the tab switch never restreams.
        flight.check_streamed(frames, single_load=True)
    if (
        len({f["workspace"] for f in frames}) != 1
        or frames[0]["tab"] == frames[-1]["tab"]
    ):
        raise RuntimeError("expected two distinct tabs in one session")
    if any(not (folder / f["image"]).is_file() for f in frames):
        raise RuntimeError("missing capture")
    moving = [f for f in frames if f["phase"] is not None and 0 < f["phase"] < 1]
    held = [f for f in frames if f["phase"] == 0]
    follow = np.asarray([f["follow"] for f in frames])
    eyes = np.asarray([f["camera"]["frame"]["eye"] for f in frames])
    if not np.isfinite(follow).all() or not np.isfinite(eyes).all():
        raise RuntimeError("nonfinite camera")
    if not held or not moving:
        raise RuntimeError("missing start or intermediate frames")
    drift = np.max(np.abs(np.asarray([f["follow"] for f in held]) - follow[0]), axis=0)
    steps = np.linalg.norm(np.diff(eyes, axis=0), axis=1)
    print(f"{len(frames)} frames, {len(moving)} moving, {len(held)} at phase zero")
    print(
        f"follow {follow[0]} -> {follow[-1]}, phase-zero drift {drift}, largest eye step {steps.max():.5g}"
    )
    if abs(follow[0, 0] - trial["zoom"]) > 0.01 or abs(follow[-1, 0] - 1) > 0.01:
        raise RuntimeError("departure zoom or resting destination is wrong")
    if drift[0] > 0.001 or max(drift[1:]) > 0.5:
        raise RuntimeError("camera jumped before Push/Pull motion")
    if trial["simulated"]:
        if len(moving) < 3:
            raise RuntimeError("insufficient simulated transition frames")
        # At 60 Hz a 420 ms switch moves across 25 draws. A single draw
        # covering a third of the camera path is a cut even if the endpoints agree.
        if steps.sum() < 1e-5 or steps.max() > steps.sum() / 3:
            raise RuntimeError("missing camera motion or a discontinuous camera step")
    counts = []
    for frame in frames:
        image = flight.image(folder, frame["image"])
        counts.append(tuple(
            np.count_nonzero(flight.chroma(image, color) > flight.SOLID)
            for color in (flight.MAGENTA, flight.CYAN)
        ))
    check_visibility(frames, counts, simulated=trial["simulated"])


def arguments():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--plugin", type=flight.world_folder)
    flight.add_world_options(parser)
    parser.add_argument(
        "--gpui", type=Path, default=checks.ROOT / "target/release/graffitty-gpui"
    )
    parser.add_argument("--evidence", type=Path, required=True)
    parser.add_argument("--zoom", type=float, default=1.6)
    parser.add_argument("--clock", choices=("simulated", "real"), default="simulated")
    flight.add_material_options(parser)
    parser.add_argument("--reverse", action="store_true")
    parser.add_argument("--verify-only", action="store_true")
    return parser


def main():
    parser = arguments()
    args = parser.parse_args()
    folder = args.evidence.resolve()
    if folder == checks.ROOT or checks.ROOT in folder.parents:
        parser.error("evidence must be outside the checkout")
    if not args.verify_only:
        if not args.plugin or not 0.5 <= args.zoom <= 2:
            parser.error("provide --plugin and a zoom from 0.5 to 2")
        os.environ.setdefault(
            "GRAFFITTY_TEST_SERVER", str(checks.ROOT / "target/release/gft")
        )
        before = checks.live_layout_hash()
        try:
            run(args, folder)
        finally:
            if checks.live_layout_hash() != before:
                raise RuntimeError("live panel layout changed during the probe")
    verify(folder, args.mobile_materials, args.streamed_materials)


if __name__ == "__main__":
    main()
