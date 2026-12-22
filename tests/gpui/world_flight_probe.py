"""Session flight over a travelling 3D world camera in GPUI (macOS, local only).

Exit 0: the departing sheet follows its wall through >= 3 moving camera
samples, and the arrival hands over to the live canvas without a jump.
Exit 1: screen-locked sheet or a handoff jump. Exit 2: the run cannot be
judged (no marker, too little camera motion, missing frames).

    cargo build --release -p graffitty-gpui --features terminal-bench -p graffitty-cli
    uv run --no-project --with websocket-client --with pillow --with numpy python \\
        tests/gpui/world_flight_probe.py --plugin=/abs/path/bistro --evidence <new dir outside the checkout>

The default clock advances 1/60 second per draw so GPU readback cannot skip
the visible part of the departure. Use --clock real to sample wall time.

Quiet: a private server and XDG home, the workspace bench's hidden window and
offscreen GPU readback (terminal_bench/workspace/world_flight.rs). Nothing is
shown or focused. Unlike fly_away_order.py (flat worlds, pinned clock), the
world camera travels from Alpha's place to Beta's on the selected clock.
Add --movie to save a silent AV1 flight.mp4 in the private evidence folder.

1. Alpha (departure) and Beta (arrival) each get one small pane, filled
   magenta and cyan. The two sessions rest at different authored places.
2. The bench switches Alpha -> Beta with Fly Away and In and captures every
   frame with the world camera that drew it, and where the departing pane
   belongs on its wall through that camera (`expected_departing`).
3. Follow vs screen-lock: the magenta painted at rest (the terminal area,
   not the pane header) is mapped through each frame's projected pane
   corners (`expected_corners`, a homography). On frames where that moved it
   >= 30 px, with >= 15% of it in view and of it seen (faint chroma, so a
   fading sheet counts), most of the magenta must lie on the expected place
   rather than the rest place, over >= 3 distinct cameras. A sheet never
   painted while its wall is in view fails.
4. Handoff: the cyan pane in the last flight frame, the first live frames and
   the live pane's content (its rectangle plus the content offset measured at
   rest) agree within 6 px.

The departure snapshots the scene drawn before its first flight frame
(`snapshot_frame`). The bench draws directly (`direct`, no readback) from
just before the switch request until then: a readback consumes that scene.
The verifier rejects captures recorded in any other order.

Streamed materials (--streamed-materials, a simulated 4 GiB device) take a
separate path. A streamed world holds one background while the destination
streams (world_preview.rs `MobileTransition`), so the camera never travels
and step 3 cannot be judged. That path does NOT test moving wall attachment.
It requires instead:

- the bench frame order above and the step 4 handoff;
- exactly two mesh loads for the one switch: the departure's, then the
  destination's, started during the flight after the snapshot;
- the start: the departure session at its rest camera, marker painted;
- the end: live frames in the arrival session at the flight's destination;
- no blank scenery on any captured frame: each edge strip stays textured and
  shows the departure scenery, the destination scenery or a blend that only
  moves toward the destination.

The world folder is read in place; its basename is the world ID. Pass the
world's own settings with --render-scale and --no-weather. A personal world's
captures may be private: keep the evidence local, never upload or commit it.
"""
import argparse
import contextlib
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import unittest

import numpy as np
from PIL import Image, ImageDraw

sys.path.insert(0, str(Path(__file__).resolve().parent))
import screen_checks as checks  # noqa: E402

# One pane, centred in AREA (layout pixels).
PANE = [276, 163, 360, 220]
MAGENTA = (255, 0, 255)
CYAN = (0, 255, 255)
# A moving sample: the camera put the departing pane this far from its rest (framebuffer px).
MOVE_PX = 30.0
MIN_SAMPLES = 3
# Marker pixels a sample needs, as a share of the marker at rest.
VISIBLE = 0.15
HANDOFF_PX = 6.0


def fill(rgb):
    """Shell text that fills the terminal with `rgb` and keeps it still."""
    r, g, b = rgb
    return (
        "stty -echo; tput civis; clear; "
        f"printf '\\033[48;2;{r};{g};{b}m'; "
        "n=$(( $(tput lines) * $(tput cols) )); printf '%*s' \"$n\" ''; "
        "sleep 100000"
    )


def world_folder(text):
    path = Path(text)
    if not path.is_absolute():
        raise argparse.ArgumentTypeError("--plugin must be an absolute path")
    path = path.resolve()
    for name in ("init.lua", f"{path.name}.mesh"):
        if not (path / name).is_file():
            raise argparse.ArgumentTypeError(f"{path} lacks {name}")
    return path


def render_scale(text):
    value = float(text)
    if not 0 < value <= 1:
        raise argparse.ArgumentTypeError("a render scale must be above 0 and at most 1")
    return value


def add_world_options(parser):
    """The world's own settings, given by whoever runs the probe."""
    parser.add_argument("--render-scale", type=render_scale, default=1.0,
                        help="the world's render_scale, also used while moving (default 1)")
    parser.add_argument("--no-weather", action="store_true", help="turn the world's weather off")


def client_config(world, scale=1.0, *, motion_scale=None, weather=True):
    # Equal scales by default: the flight must not change the scenery's resolution.
    motion_scale = scale if motion_scale is None else motion_scale
    lines = [
        'cursor_blink="off"',
        f"[worlds.{world}]",
        f"render_scale={scale}",
        f"motion_render_scale={motion_scale}",
        f"[worlds.{world}.session_switch]",
        'effect="fly_away_and_in"',
    ]
    if not weather:
        lines += [f"[worlds.{world}.weather]", 'kind="none"']
    return "\n".join(lines) + "\n"


def prepare(local, name, command):
    """`name` with one free pane at PANE, running a fixed shell fixture. Returns its workspace ID."""
    client = checks.PrivateClient(local, name, timeout=30)
    try:
        state = client.topology["workspace_state"]
        (tab_id, tab), = state["layout"]["tabs"].items()
        tab.update(enabled=False, physics=False)
        (window,) = tab["windows"]
        window["rect"] = PANE
        pane = client.topology["panes"][0]["id"]
        edit = dict(op="tab", tab=int(tab_id), layout=tab, settings=dict(area=checks.AREA))
        reply = client.action("workspace_edit", pane, expected_revision=state["revision"], edit=edit)
        if "error" in reply:
            raise RuntimeError(reply)
        reply = client.action("rpc", pane, method="pane.send", params=dict(target=f"t{pane}", text=command, enter=True))
        if "error" in reply:
            raise RuntimeError(reply)
        return client.topology["workspace"]
    finally:
        client.socket.close()


# Simulated device memory (GRAFFITTY_TEST_WORLD_MEMORY_MIB). At 5 GiB and
# above a phone retains its materials; below it streams them
# (graffitty_world_core::landscape::mobile_material_budget).
MOBILE_MIB = 8192
STREAMED_MIB = 4096


def check_retention(frames):
    for index, frame in enumerate(frames):
        if frame.get("materials") != ["retained", 1]:
            raise Invalid(f"frame {index} expected one retained mesh load, got {frame.get('materials')}")


def check_streamed(frames, *, single_load):
    """Every frame streams its materials. Mesh loads count up and never reset.

    A streamed world opens its mesh again for each new place or canvas size
    (world_preview.rs `start`), so a session flight may load more than once.
    `single_load` requires the one load a tab switch within a session keeps.
    """
    previous = 1
    for index, frame in enumerate(frames):
        materials = frame.get("materials")
        loads = materials[1] if isinstance(materials, list) and len(materials) == 2 else None
        if (materials[0] if loads is not None else None) != "streamed" or type(loads) is not int:
            raise Invalid(f"frame {index} expected streamed materials, got {materials}")
        if loads < previous or (single_load and loads != 1):
            want = "one streamed mesh load" if single_load else f"at least {previous} streamed mesh loads"
            raise Invalid(f"frame {index} expected {want}, got {materials}")
        previous = loads
    return previous


def materials_env(env, *, mobile_materials=False, streamed_materials=False):
    """Simulate the device memory of one material policy (the default: desktop)."""
    if mobile_materials and streamed_materials:
        raise ValueError("choose mobile or streamed materials, not both")
    if mobile_materials:
        env["GRAFFITTY_TEST_WORLD_MEMORY_MIB"] = str(MOBILE_MIB)
    elif streamed_materials:
        env["GRAFFITTY_TEST_WORLD_MEMORY_MIB"] = str(STREAMED_MIB)


def add_material_options(parser):
    """--mobile-materials or --streamed-materials, never both."""
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--mobile-materials", action="store_true",
                       help=f"simulate a {MOBILE_MIB // 1024} GiB device and require one retained mesh load")
    group.add_argument("--streamed-materials", action="store_true",
                       help=f"simulate a {STREAMED_MIB // 1024} GiB device and require streamed materials on every frame")


def run(binary, plugin, folder, clock, *, commands=None, mobile_materials=False, departure_zoom=None,
        scale=1.0, weather=True, streamed_materials=False):
    if mobile_materials and streamed_materials:
        raise ValueError("choose mobile or streamed materials, not both")
    folder.mkdir(parents=True, exist_ok=False)
    env = checks.isolated_env(folder)
    materials_env(env, mobile_materials=mobile_materials, streamed_materials=streamed_materials)
    if departure_zoom is not None:
        env["GRAFFITTY_TEST_FLIGHT_ZOOM"] = str(departure_zoom)
    env["GRAFFITTY_TEST_WORLD_FLIGHT_CLOCK"] = clock
    with (folder / "config/graffitty/client.toml").open("a") as config:
        config.write(client_config(plugin.name, scale, weather=weather))
    with checks.PrivateServer(env, folder, "/bin/sh") as private:
        local = json.loads(private.descriptor.read_text())["local"]
        # Server order decides the places: Alpha first, Beta second.
        first, second = commands or (fill(MAGENTA), fill(CYAN))
        prepare(local, "Alpha", first)
        home = prepare(local, "Beta", second)
        time.sleep(1.0)
        env.update(GRAFFITTY_TEST_WORLD_FLIGHT="1", GRAFFITTY_TEST_GRID_DIR=str(folder), GRAFFITTY_TEST_HOME=home)
        with (folder / "app.log").open("w") as log:
            subprocess.run([str(binary), "--workspace=Alpha", f"--plugin={plugin}", "--bench-workspace",
                            f"--session-connection={private.descriptor}"],
                           env=env, timeout=240, stdout=log, stderr=subprocess.STDOUT, check=True)


# Marker chroma: (R+B)/2 - G for magenta, (G+B)/2 - R for cyan. Opaque paint
# gives ~255; FAINT keeps the departing chrome while it fades (opacity ~0.2
# over the world still clears it), SOLID is paint at full opacity.
SOLID = 60
FAINT = 30


def chroma(image, rgb):
    a = image.astype(np.int16)  # Two 8-bit channels sum to at most 510.
    r, g, b = a[..., 0], a[..., 1], a[..., 2]
    if rgb == MAGENTA:
        return np.where(np.abs(r - b) < 70, (r + b) // 2 - g, 0)
    return np.where(np.abs(g - b) < 70, (g + b) // 2 - r, 0)


def image(folder, name):
    return np.asarray(Image.open(folder / name).convert("RGB"))


def blob(found):
    """Count, robust centre and 1-99 % box of a boolean mask."""
    ys, xs = np.nonzero(found)
    if len(xs) == 0:
        return {"count": 0}
    lo_x, hi_x = np.percentile(xs, [1, 99])
    lo_y, hi_y = np.percentile(ys, [1, 99])
    return {"count": int(len(xs)), "centre": [float(np.median(xs)), float(np.median(ys))],
            "box": [float(lo_x), float(lo_y), float(hi_x), float(hi_y)]}


def centre(rect):
    return np.array([rect[0] + rect[2] / 2, rect[1] + rect[3] / 2])


def corners(rect):
    x, y, w, h = rect
    return [[x, y], [x + w, y], [x + w, y + h], [x, y + h]]


def homography(src, dst):
    """The projective map taking 4 points `src` to `dst`."""
    rows, rhs = [], []
    for (x, y), (u, v) in zip(src, dst):
        rows += [[x, y, 1, 0, 0, 0, -u * x, -u * y], [0, 0, 0, x, y, 1, -v * x, -v * y]]
        rhs += [u, v]
    h = np.linalg.solve(np.array(rows, float), np.array(rhs, float))
    return np.append(h, 1.0).reshape(3, 3)


def apply(h, points):
    out = []
    for x, y in points:
        p = h @ np.array([x, y, 1.0])
        out.append([p[0] / p[2], p[1] / p[2]])
    return out


def polygon(points, shape):
    """Boolean mask of a polygon, clipped to the image."""
    canvas = Image.new("1", (shape[1], shape[0]), 0)
    ImageDraw.Draw(canvas).polygon([tuple(p) for p in points], fill=1)
    return np.asarray(canvas, dtype=bool)


class Invalid(RuntimeError):
    """The run cannot be judged."""


def departure(folder, record, frames, rest_content, rest_mask):
    """Follow vs screen-lock samples for the departing sheet's painted content."""
    pane = corners(record["departing_pane"])
    content = [[rest_content[0], rest_content[1]], [rest_content[2], rest_content[1]],
               [rest_content[2], rest_content[3]], [rest_content[0], rest_content[3]]]
    rest_centre = np.mean(content, axis=0)
    rest_area = int(rest_mask.sum())
    samples, painted = [], 0
    for frame in frames:
        if not frame["flying"] or frame.get("snapshot_frame"):
            continue
        shot = image(folder, frame["image"])
        strength = chroma(shot, MAGENTA)
        faint = strength > FAINT
        if frame.get("expected_corners") is None:
            painted += int((faint & rest_mask).sum() > VISIBLE * rest_area)
            continue
        h = homography(pane, frame["expected_corners"])
        quad = apply(h, content)
        want = polygon(quad, shot.shape[:2])
        visible = int(want.sum())
        moved = float(np.linalg.norm(np.mean(quad, axis=0) - rest_centre))
        # Only the two places the sheet can be count: noise elsewhere (lights,
        # UI accents) favours neither.
        seen = faint & (want | rest_mask)
        count = int(seen.sum())
        sample = {"index": frame["index"], "ms": frame["ms"] if frame["sim_ms"] is None else frame["sim_ms"],
                  "wall_ms": frame["ms"], "camera_moved_px": moved,
                  "expected_visible_px": visible, "count": count,
                  "mean_chroma": float(strength[seen].mean()) if count else 0.0,
                  "eye": frame["camera"]["frame"]["eye"] if frame.get("camera") else None}
        if count:
            sample["on_expected"] = float((seen & want).sum() / count)
            sample["on_rest"] = float((seen & rest_mask).sum() / count)
            sample["follows"] = sample["on_expected"] > sample["on_rest"]
        sample["judged"] = (moved >= MOVE_PX and visible >= VISIBLE * rest_area
                            and count >= VISIBLE * min(visible, rest_area) and sample["eye"] is not None)
        samples.append(sample)
    return samples, painted


def check_order(order):
    """The index of the first flight frame, which must snapshot a direct draw."""
    first = next((i for i, f in enumerate(order) if f["flying"]), None)
    if first is None or not order[first].get("snapshot_frame") or first == 0 or not order[first - 1].get("direct"):
        raise Invalid(f"bench frame order: the first flight frame ({first}) must snapshot a direct draw")
    return first


def rest_marker(folder, record, frames):
    """The departing pane's painted content at rest (the first frame, before
    the flight): the terminal area inside the pane, not its header.
    Returns its mask, blob and the pane rectangle -> content offset."""
    rest_rect = record["departing_pane"]
    if frames[0]["flying"]:
        raise Invalid("the first captured frame already flies: no departure at rest")
    rest_mask = chroma(image(folder, frames[0]["image"]), MAGENTA) > SOLID
    rest = blob(rest_mask)
    if rest["count"] < 0.3 * rest_rect[2] * rest_rect[3]:
        raise Invalid(f"magenta departure marker missing at rest ({rest['count']} px for pane {rest_rect})")
    # Only the painted content: stray magenta elsewhere (UI accents) is not the sheet.
    x0, y0, x1, y1 = rest["box"]
    rest_mask &= polygon([[x0, y0], [x1, y0], [x1, y1], [x0, y1]], rest_mask.shape)
    rest = blob(rest_mask)
    # Pane rectangle -> painted content: the same for both panes (same size).
    offset = np.array(rest["centre"]) - centre(rest_rect)
    return rest_mask, rest, offset


def handoff(folder, record, frames, offset, problems):
    """The cyan pane on the live canvas, where its rectangle puts content."""
    rest_rect = record["departing_pane"]
    flying = [f for f in frames if f["flying"]]
    live = [f for f in frames if f["stage"].startswith("Live")]
    if not flying or not live:
        raise Invalid(f"flight frames {len(flying)}, live frames {len(live)}")
    shown = [blob(chroma(image(folder, f["image"]), CYAN) > SOLID) for f in live]
    # An earlier image can hide a blank frame at handoff.
    last = blob(chroma(image(folder, flying[-1]["image"]), CYAN) > SOLID)
    if not last["count"]:
        problems.append(f"arrival missing from final flight frame {flying[-1]['index']}")
    for frame, marker in zip(live[1:], shown[1:]):
        if not marker["count"]:
            problems.append(f"arrival missing from live frame {frame['index']}")
    panes = live[0].get("live_panes") or []
    if shown[0]["count"] == 0 or len(panes) != 1:
        raise Invalid(f"no cyan live pane (count {shown[0]['count']}, live panes {panes})")
    if max(abs(panes[0][2] - rest_rect[2]), abs(panes[0][3] - rest_rect[3])) > 2:
        raise Invalid(f"arrival pane {panes[0]} differs in size from the departure {rest_rect}: no shared content offset")
    hand = {"show_live_last_flight": flying[-1].get("show_live")}
    hand["live_vs_rect_px"] = float(np.linalg.norm(np.array(shown[0]["centre"]) - (centre(panes[0]) + offset)))
    hand["live_drift_px"] = max(float(np.linalg.norm(np.array(s["centre"]) - np.array(shown[0]["centre"]))) for s in shown if s["count"])
    hand["last_flight_vs_live_px"] = (float(np.linalg.norm(np.array(last["centre"]) - np.array(shown[0]["centre"])))
                                      if last["count"] else None)
    if hand["live_vs_rect_px"] > HANDOFF_PX:
        problems.append(f"live canvas draws the arrival {hand['live_vs_rect_px']:.1f} px from its pane's content")
    if hand["live_drift_px"] > 2.0:
        problems.append(f"the live canvas still moves {hand['live_drift_px']:.1f} px after the flight")
    if hand["last_flight_vs_live_px"] is not None and hand["last_flight_vs_live_px"] > HANDOFF_PX:
        problems.append(f"handoff jumps {hand['last_flight_vs_live_px']:.1f} px from the last flight frame")
    return hand


# Streamed flight (verify_streamed). One session switch streams the mesh
# twice: the departure's first paint, then the destination after the space
# change (world_preview.rs `paint` -> `start`). A resize adds a load; the
# fixture's canvas keeps one size.
STREAMED_SWITCH_LOADS = 2
# Edge strips (framebuffer px) outside the fixture's panes. The window chrome
# is translucent, so the strips show the scenery through it.
STRIP_PX = 32
# Blank scenery: a strip's luminance spread below this (grey levels), or below
# TEXTURE_SHARE of the textured departure and destination strips. Captured
# streamed flights stay at >= 5.7.
MIN_STRIP_STD = 3.0
TEXTURE_SHARE = 0.5
# Mean distance (grey levels) a strip may keep from the nearest blend of the
# departure and destination strips. Captured streamed flights stay <= 1.0.
BLEND_RESIDUAL = 3.0
# Strips that differ less than this between departure and destination carry
# no blend direction.
SEPARATION = 2.0
# How far a strip's blend may fall back toward the departure.
REVERSAL = 0.05
# The blend every live frame must reach.
LIVE_BLEND = 0.95
POSE_EPS = 1e-3


def same_pose(a, b):
    """Two recorded world cameras (eye, rotation, rect, distance) agree."""
    if not a or not b:
        return False
    def values(camera):
        frame = camera["frame"]
        return [*frame["eye"], *frame["rotation"], *frame["rect"], camera["distance"]]
    return bool(np.allclose(values(a), values(b), atol=POSE_EPS))


def check_streamed_switch(order, first):
    """Exactly STREAMED_SWITCH_LOADS mesh loads, the second started during the
    flight after its snapshot (`first`). Returns the frame that started it."""
    loads = check_streamed(order, single_load=False)
    early = next((i for i, f in enumerate(order[:first + 1]) if f["materials"][1] != 1), None)
    if early is not None:
        raise Invalid(f"frame {early} streams the mesh again before the flight's snapshot (frame {first}): {order[early]['materials']}")
    if loads != STREAMED_SWITCH_LOADS:
        raise Invalid(f"{loads} streamed mesh loads for one session switch, expected {STREAMED_SWITCH_LOADS} "
                      "(the departure's, then the destination's)")
    step = next(i for i, f in enumerate(order) if f["materials"][1] == STREAMED_SWITCH_LOADS)
    if not order[step]["flying"]:
        raise Invalid(f"the destination starts streaming on frame {step} ({order[step]['stage']}), outside the flight")
    return step


def edge_strips(shot):
    """Luminance of the four STRIP_PX edge strips of one capture."""
    lum = shot.astype(np.float32).mean(axis=2)
    return {"top": lum[:STRIP_PX], "bottom": lum[-STRIP_PX:], "left": lum[:, :STRIP_PX], "right": lum[:, -STRIP_PX:]}


def scenery(frames, strips, problems):
    """Blank-scenery check over every captured frame's edge strips.

    Each strip must stay textured and match a blend (1 - a) * departure +
    a * destination, the first and last captures being the references. On
    strips where the two places differ, `a` never falls back and every live
    frame shows the destination. A blank, flashed or foreign frame breaks
    that continuity. Returns per-edge statistics.
    """
    start, end = strips[0], strips[-1]
    separated = {e for e in start if float(np.abs(end[e] - start[e]).mean()) >= SEPARATION}
    if not separated:
        raise Invalid("the departure and destination scenery look alike on every edge: the switch cannot be seen")
    stats = {e: {"separation": float(np.abs(end[e] - start[e]).mean()), "min_std": float("inf"),
                 "max_residual": 0.0, "blend_frames": []} for e in start}
    peak = dict.fromkeys(separated, 0.0)
    for frame, strip in zip(frames, strips):
        index = frame["index"]
        for edge, pixels in strip.items():
            span = end[edge] - start[edge]
            norm = float((span * span).sum())
            blend = float(np.clip(((pixels - start[edge]) * span).sum() / norm, 0.0, 1.0)) if norm else 0.0
            residual = float(np.abs(pixels - start[edge] - blend * span).mean())
            spread = float(pixels.std())
            floor = max(MIN_STRIP_STD, TEXTURE_SHARE * float(min(start[edge].std(), end[edge].std())))
            stat = stats[edge]
            stat["min_std"] = min(stat["min_std"], spread)
            stat["max_residual"] = max(stat["max_residual"], residual)
            if spread < floor:
                problems.append(f"frame {index}: blank scenery on the {edge} edge (spread {spread:.1f} < {floor:.1f})")
                continue
            if residual > BLEND_RESIDUAL:
                problems.append(f"frame {index}: the {edge} edge shows neither place's scenery (off by {residual:.1f})")
                continue
            if edge not in separated:
                continue
            if 0.1 < blend < 0.9:  # Reported only: where the cross-fade shows.
                stat["blend_frames"].append(index)
            if blend < peak[edge] - REVERSAL:
                problems.append(f"frame {index}: the {edge} edge turns back toward the departure ({peak[edge]:.2f} -> {blend:.2f})")
            peak[edge] = max(peak[edge], blend)
            if frame["stage"].startswith("Live") and blend < LIVE_BLEND:
                problems.append(f"live frame {index}: the {edge} edge still shows the departure ({blend:.2f})")
    return stats


def verify_streamed(folder, record):
    """Streamed flight: handoff, loads, start, end and blank scenery.

    NOT TESTED: moving wall attachment. A streamed world holds one background
    while the destination streams, so no frame moves the camera with the
    departure in view (step 3 of the module docstring).
    """
    order = record["frames"]
    first = check_order(order)
    stream_step = check_streamed_switch(order, first)
    frames = [f for f in order if f.get("image")]
    if not frames:
        raise Invalid("no captured frames")
    problems = []
    summary = {"world": record.get("world"), "renderer": record.get("renderer"), "clock": record["clock"],
               "materials": "streamed", "not_tested": ["moving wall attachment (streamed worlds hold a background)"],
               "mesh_loads": STREAMED_SWITCH_LOADS, "destination_stream_frame": stream_step}

    # Start: the departure session at rest, its marker painted.
    start = frames[0]
    if start["stage"] != "Still" or start.get("workspace") != record["away"]:
        raise Invalid(f"the capture starts in {start.get('workspace')} ({start['stage']}), not at rest in {record['away']}")
    if not same_pose(start.get("camera"), record["rest_camera"]):
        raise Invalid("the first capture is not drawn from the departure's rest camera")
    _, _, offset = rest_marker(folder, record, frames)
    summary["content_offset_px"] = offset.tolist()

    # End: the flight's destination, then live frames there in the arrival session.
    after = [f for f in order[first + 1:] if f["flying"]]
    places = [f.get("destination") for f in after]
    if not places or any(p is None for p in places):
        raise Invalid("flight frames after the snapshot lack a destination camera")
    destination = places[0]
    if same_pose(destination, record["rest_camera"]):
        raise Invalid("the destination is the departure's rest camera: no switch to see")
    moved = next((f["index"] for f, p in zip(after, places) if not same_pose(p, destination)), None)
    if moved is not None:
        problems.append(f"the flight's destination changes on frame {moved}")
    live = [f for f in order if f["stage"].startswith("Live")]
    for frame in live:
        if frame.get("workspace") != record["home"]:
            problems.append(f"live frame {frame['index']} shows {frame.get('workspace')}, not {record['home']}")
            break
    for frame in live[-1:]:
        for key in ("camera", "scenery_camera"):
            if not same_pose(frame.get(key), destination):
                problems.append(f"live frame {frame['index']}'s {key} is not the flight's destination")

    summary["handoff"] = hand = handoff(folder, record, frames, offset, problems)
    summary["scenery"] = scenery(frames, [edge_strips(image(folder, f["image"])) for f in frames], problems)
    summary["problems"] = problems
    (folder / "summary.json").write_text(json.dumps(summary, indent=2))
    print("streamed flight: not testing moving wall attachment (the background is held, the camera does not travel)")
    print("clock:", record["clock"])
    print(f"streamed mesh loads: {STREAMED_SWITCH_LOADS}, destination streams from frame {stream_step}")
    print("handoff:", json.dumps(hand))
    for edge, stat in summary["scenery"].items():
        print(f"{edge} edge: spread >= {stat['min_std']:.1f}, residual <= {stat['max_residual']:.2f}, "
              f"separation {stat['separation']:.1f}, blending on frames {stat['blend_frames']}")
    for problem in problems:
        print("problem:", problem)
    return 1 if problems else 0


def verify(folder, mobile_materials=False, streamed_materials=False):
    if mobile_materials and streamed_materials:
        raise ValueError("choose mobile or streamed materials, not both")
    record = json.loads((folder / "world-flight.json").read_text())
    if streamed_materials:
        return verify_streamed(folder, record)
    order = record["frames"]
    if mobile_materials:
        check_retention(order)
    check_order(order)
    frames = [f for f in order if f.get("image")]
    if not frames:
        raise Invalid("no captured frames")
    summary = {"world": record.get("world"), "renderer": record.get("renderer"), "clock": record["clock"], "handoff": {}}
    problems = []
    rest_mask, rest, offset = rest_marker(folder, record, frames)
    summary["content_offset_px"] = offset.tolist()
    summary["handoff"] = hand = handoff(folder, record, frames, offset, problems)
    flying = [f for f in frames if f["flying"]]

    samples, painted = departure(folder, record, frames, rest["box"], rest_mask)
    summary["samples"] = samples
    judged = [s for s in samples if s["judged"]]
    distinct = {tuple(round(v, 3) for v in s["eye"]) for s in judged}
    summary["moving_samples"] = len(judged)
    summary["distinct_cameras"] = len(distinct)
    summary["problems"] = problems
    (folder / "summary.json").write_text(json.dumps(summary, indent=2))
    print("clock:", record["clock"])
    print("handoff:", json.dumps(hand))
    for s in samples:
        print(f"frame {s['index']:3d} {s['ms']:7.1f} ms: moved {s['camera_moved_px']:7.1f} px, visible {s['expected_visible_px']:7d}, "
              f"seen {s['count']:7d} (chroma {s['mean_chroma']:5.1f}), on expected {s.get('on_expected', 0):.2f}, "
              f"on rest {s.get('on_rest', 0):.2f}{' judged' if s['judged'] else ''}")
    if not samples and any(f["flying"] for f in frames):
        raise Invalid("captures predate expected_corners (rerun with the current bench); "
                      f"departing content painted in {painted} of {len(flying)} flight frames")
    shown_any = [x for x in samples if x["expected_visible_px"] >= VISIBLE * rest["count"]]
    if shown_any and not any(x["count"] >= VISIBLE * min(x["expected_visible_px"], rest["count"]) for x in shown_any):
        problems.append(f"departing sheet not painted in any of {len(shown_any)} flight frames where its wall is in view")
        summary["problems"] = problems
        (folder / "summary.json").write_text(json.dumps(summary, indent=2))
        for problem in problems:
            print("problem:", problem)
        return 1
    if len(judged) < MIN_SAMPLES or len(distinct) < MIN_SAMPLES:
        raise Invalid(f"{len(judged)} judged samples over {len(distinct)} cameras "
                      f"(need {MIN_SAMPLES}: camera moved >= {MOVE_PX} px with the departure visible)")
    followed = sum(s.get("follows", False) for s in judged)
    summary["followed"] = followed
    if followed < MIN_SAMPLES or followed * 2 <= len(judged):
        problems.append(f"screen-locked departing sheet: {followed} of {len(judged)} judged samples follow the wall")
    summary["problems"] = problems
    (folder / "summary.json").write_text(json.dumps(summary, indent=2))
    for problem in problems:
        print("problem:", problem)
    return 1 if problems else 0


def arguments():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--plugin", type=world_folder, help="absolute world folder, named by its world ID (not for --verify-only)")
    add_world_options(parser)
    parser.add_argument("--gpui", type=Path, default=checks.ROOT / "target/release/graffitty-gpui")
    parser.add_argument("--evidence", type=Path, required=True, help="new directory outside the checkout")
    parser.add_argument("--clock", choices=("simulated", "real"), default="simulated",
                        help="advance once per draw or use elapsed wall time")
    add_material_options(parser)
    parser.add_argument("--verify-only", action="store_true", help="re-check an existing evidence directory")
    parser.add_argument("--movie", action="store_true", help="encode flight.mp4 using FFmpeg (simulated clock)")
    return parser


def main():
    parser = arguments()
    args = parser.parse_args()
    if args.movie and args.clock == "real":
        parser.error("--movie requires the simulated clock")
    evidence = args.evidence.resolve()
    if evidence == checks.ROOT or checks.ROOT in evidence.parents:
        raise SystemExit("--evidence must be outside the checkout: the captures may show a private world")
    os.environ.setdefault("GRAFFITTY_TEST_SERVER", str(checks.ROOT / "target/release/gft"))
    if not args.verify_only:
        if args.plugin is None:
            parser.error("--plugin is required unless --verify-only")
        before = checks.live_layout_hash()
        try:
            run(args.gpui.resolve(), args.plugin, evidence, args.clock, mobile_materials=args.mobile_materials,
                streamed_materials=args.streamed_materials, scale=args.render_scale, weather=not args.no_weather)
        finally:
            if checks.live_layout_hash() != before:
                raise RuntimeError(f"User layout file {checks.LIVE_LAYOUT} changed during the probe")
    if args.movie:
        sys.path.insert(0, str(checks.ROOT / "videos/shared"))
        from gpui_movie import export
        try:
            print("Movie saved to", export(evidence, evidence / "flight.mp4"))
        except (OSError, ValueError, RuntimeError, subprocess.CalledProcessError) as error:
            parser.error(f"movie export failed: {error}")
    try:
        return verify(evidence, args.mobile_materials, args.streamed_materials)
    except Invalid as error:
        print(f"Cannot judge: {error}", file=sys.stderr)
        return 2


def _camera(eye):
    return {"frame": {"eye": list(eye), "rotation": [0.0, 0.0, 0.0, 1.0], "rect": [-1.0, -1.0, 2.0, 2.0]}, "distance": 2.5}


class StreamedFlightTests(unittest.TestCase):
    """Synthetic --streamed-materials captures (python -m unittest world_flight_probe)."""

    SIZE = (160, 240)  # rows, columns
    PANE = [80, 50, 80, 60]
    REST = _camera([0.0, 2.0, 0.0])
    HOME = _camera([4.0, 2.0, 6.0])

    @classmethod
    def place(cls, seed):
        grey = np.random.default_rng(seed).integers(40, 200, cls.SIZE, dtype=np.uint8)
        return np.repeat(grey[..., None], 3, axis=2)

    def paint(self, shot, rgb, dx=0):
        x, y, w, h = self.PANE
        shot = shot.copy()
        shot[y:y + h, x + dx:x + dx + w] = rgb
        return shot

    def capture(self, edit=None):
        """Rest, two direct draws, the snapshot, a held background, a blend, the
        arrival, then live frames. `edit(record, shots)` breaks one part."""
        away, home = self.place(1), self.place(2)
        frames, shots = [], {}

        def frame(stage, flying=False, shot=None, loads=1):
            index = len(frames)
            camera = self.HOME if stage.startswith("Live") or (flying and index > 3) else self.REST
            frames.append(dict(index=index, stage=stage, flying=flying, direct=shot is None, snapshot_frame=False,
                               image=None if shot is None else f"frame-{index:03d}.png", materials=["streamed", loads],
                               workspace="$2" if flying or stage.startswith("Live") else "$1", camera=camera,
                               scenery_camera=camera, destination=camera if flying else None, expected_corners=None,
                               live_panes=[self.PANE] if stage.startswith("Live") else None, show_live=False,
                               ms=16.7 * index, sim_ms=16.7 * index))
            if shot is not None:
                shots[index] = shot

        frame("Still", shot=self.paint(away, MAGENTA))
        frame("Primed")
        frame("Fly")
        frame("Fly", True, away)
        frames[-1]["snapshot_frame"] = True
        for _ in range(4):
            frame("Fly", True, away, 2)
        for share in (0.4, 0.7):
            frame("Fly", True, (away * (1 - share) + home * share).astype(np.uint8), 2)
        for _ in range(4):
            frame("Fly", True, self.paint(home, CYAN), 2)
        for n in range(4):
            frame(f"Live({n})", shot=self.paint(home, CYAN), loads=2)
        record = dict(away="$1", home="$2", world="synthetic", renderer="test", clock="simulated 60 Hz",
                      departing_pane=self.PANE, rest_camera=self.REST, frames=frames)
        if edit:
            edit(record, shots)
        folder = Path(self.enterContext(tempfile.TemporaryDirectory()))
        for index, shot in shots.items():
            Image.fromarray(shot).save(folder / f"frame-{index:03d}.png")
        (folder / "world-flight.json").write_text(json.dumps(record))
        return folder

    def verify(self, edit=None, **options):
        folder = self.capture(edit)
        with contextlib.redirect_stdout(io.StringIO()):
            code = verify(folder, **(options or dict(streamed_materials=True)))
        return code, json.loads((folder / "summary.json").read_text())

    def test_a_streamed_flight_passes_and_says_what_it_skips(self):
        code, summary = self.verify()
        self.assertEqual((code, summary["problems"]), (0, []))
        self.assertEqual(summary["mesh_loads"], 2)
        self.assertTrue(any("moving wall attachment" in item for item in summary["not_tested"]))
        self.assertEqual(summary["scenery"]["left"]["blend_frames"], [8, 9])

    def test_blank_foreign_or_reverting_scenery_fails_on_its_frame(self):
        breaks = {
            "blank scenery": lambda record, shots: shots.__setitem__(6, np.full_like(shots[6], 30)),
            "neither place": lambda record, shots: shots.__setitem__(6, self.place(3)),
            "turns back": lambda record, shots: shots.__setitem__(11, self.place(1)),
            "still shows the departure": lambda record, shots: shots.__setitem__(15, self.paint(self.place(1), CYAN)),
        }
        for words, edit in breaks.items():
            with self.subTest(words):
                code, summary = self.verify(edit)
                self.assertEqual(code, 1)
                self.assertTrue(any(words in p for p in summary["problems"]), summary["problems"])

    def test_only_two_loads_with_the_second_inside_the_flight_pass(self):
        def loads(change):
            def edit(record, shots):
                for frame in record["frames"]:
                    frame["materials"][1] = change(frame)
            return edit
        wrong = [
            ("expected 2", loads(lambda f: 1)),
            ("expected 2", loads(lambda f: 3 if f["stage"].startswith("Live") else f["materials"][1])),
            ("before the flight's snapshot", loads(lambda f: 1 if f["index"] < 2 else 2)),
            ("outside the flight", loads(lambda f: 2 if f["stage"].startswith("Live") else 1)),
        ]
        for case, (words, edit) in enumerate(wrong):
            with self.subTest(case=case, words=words), self.assertRaisesRegex(Invalid, words):
                self.verify(edit)

    def test_the_start_and_end_must_be_the_two_sessions(self):
        def at(index, **values):
            return lambda record, shots: record["frames"][index].update(values)
        with self.assertRaisesRegex(Invalid, "not at rest"):
            self.verify(at(0, workspace="$2"))
        with self.assertRaisesRegex(Invalid, "rest camera"):
            self.verify(at(0, camera=self.HOME))
        for words, edit in (("not $2", at(16, workspace="$1")), ("not the flight's destination", at(17, camera=self.REST)),
                            ("destination changes", at(10, destination=_camera([9.0, 2.0, 6.0])))):
            with self.subTest(words):
                code, summary = self.verify(edit)
                self.assertEqual(code, 1)
                self.assertTrue(any(words in p for p in summary["problems"]), summary["problems"])

    def test_a_handoff_jump_fails(self):
        code, summary = self.verify(lambda record, shots: shots.__setitem__(13, self.paint(self.place(2), CYAN, dx=-20)))
        self.assertEqual(code, 1)
        self.assertTrue(any("handoff jumps" in p for p in summary["problems"]), summary["problems"])

    def test_the_retained_and_desktop_checks_stay_strict(self):
        with self.assertRaisesRegex(Invalid, "expected one retained mesh load"):
            self.verify(None, mobile_materials=True)
        with self.assertRaisesRegex(Invalid, "predate expected_corners"):
            self.verify(None, streamed_materials=False)


if __name__ == "__main__":
    sys.exit(main())
