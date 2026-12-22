#!/usr/bin/env python3
# /// script
# dependencies = ["Pillow>=12,<13", "numpy>=2", "websocket-client"]
# ///
"""Fly Away arrival in GPUI: the graph wire draws sharp over its blurred
selection glow and under the panes, as Godot's TabTransition2D does.

Quiet: a private server, the workspace bench's hidden window and offscreen
GPU readback. No display link, presentation or Screen Recording; nothing is
shown or focused. Build first (terminal-bench feature, release):

    cargo build --release -p graffitty-gpui --features terminal-bench   # wgpu
    uv run tests/gpui/fly_away_order.py --evidence <new directory>

Add --no-default-features to the build for native Metal. --godot <dir> prints
Godot's graph-order.json (tests/godot/test_session_effects.py --case
graph-order) beside GPUI's result.
"""
import argparse
import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import sys
import time

import numpy as np
from PIL import Image, ImageFilter

sys.path.insert(0, str(Path(__file__).resolve().parent))
import screen_checks as checks

# Two panes in Beta with a gap the wire crosses, next to the focus glow.
RECTS = [[100, 100, 530, 292], [760, 100, 530, 292]]


def prepare_beta(local):
    client = checks.PrivateClient(local, "Beta", timeout=30)
    try:
        if len(client.topology["panes"]) < 2:
            reply = client.action("create", client.topology["panes"][0]["id"], kind="pane")
            if "created" not in reply:
                raise RuntimeError(reply)
    finally:
        client.socket.close()
    time.sleep(.8)
    client = checks.PrivateClient(local, "Beta", timeout=30)
    try:
        state = client.topology["workspace_state"]
        (tab_id, tab), = state["layout"]["tabs"].items()
        tab.update(enabled=False, physics=False)
        if len(tab["windows"]) != 2:
            raise RuntimeError(f"Expected 2 Beta panes, got {len(tab['windows'])}")
        for pane, rect in zip(tab["windows"], RECTS):
            pane["rect"] = rect
        edit = dict(op="tab", tab=int(tab_id), layout=tab, settings=None)
        reply = client.action("workspace_edit", client.topology["panes"][0]["id"], expected_revision=state["revision"], edit=edit)
        if "error" in reply:
            raise RuntimeError(reply)
        # Shaded blocks expose blend differences that opaque letters hide.
        # Keep the second half on the translucent default pane background.
        # A two-line prompt adds faint text, a sparse row and a wide glyph.
        command = (
            r"PS1=; clear; printf '\033[38;2;190;95;40;48;2;38;60;91m░░░░░░▒▒▓▓█"
            r"\033[0m░░░░░░▒▒▓▓█ Ab\n<\033[1;2;37mhost\033[0m>\033[1;36m~\033[0m"
            r"\n🕙 12:00:00 \033[1;32m❯\033[0m\n\033[1;2;31m░░░░░░░░░░░░\033[0m'"
        )
        for pane in client.topology["panes"]:
            pid = pane["id"]
            reply = client.action("rpc", pid, method="pane.send",
                                  params=dict(target=f"t{pid}", text=command, enter=True))
            if "error" in reply:
                raise RuntimeError(reply)
        workspace = client.topology["workspace"]
    finally:
        client.socket.close()
    # The bench starts as soon as Beta has two frames; the wire and glow
    # geometry need the edited rectangles first.
    deadline = time.monotonic() + 10
    while True:
        client = checks.PrivateClient(local, "Beta", timeout=30)
        try:
            tab, = client.topology["workspace_state"]["layout"]["tabs"].values()
            if sorted(w["rect"] for w in tab["windows"]) == sorted(RECTS):
                return workspace
        finally:
            client.socket.close()
        if time.monotonic() > deadline:
            raise RuntimeError(f"Beta rectangles never applied: {tab['windows']}")
        time.sleep(.2)


def prepare_narrow(local):
    """Leave a narrow tiled terminal running with a stable grid label and a changing counter."""
    client = checks.PrivateClient(local, "Narrow", timeout=30)
    try:
        pane, = client.topology["panes"]
        tab, = client.topology["tabs"]
        pid, tid = pane["id"], tab["id"]
        client.action("main_view", tab=tid, pane=f"t{pid}", active=True)
        state = client.action("workspace_get")["workspace_state"]
        layout = state["layout"]["tabs"][str(tid)]
        layout["enabled"] = True
        area = [0, 34, 460, 320]
        edit = dict(op="tab", tab=tid, layout=layout, settings=dict(area=area))
        reply = client.action("workspace_edit", expected_revision=state["revision"], edit=edit, claim=True)
        if reply.get("workspace_state", {}).get("tabs", {}).get(str(tid), {}).get("area") != area:
            raise RuntimeError(reply)
        program = r"""
import os, time
initial = os.get_terminal_size()
last = None
for tick in range(1800):
    grid = os.get_terminal_size()
    if grid != last:
        if last is not None:
            # The counter wakes before the resize handler redraws the grid.
            time.sleep(.030)
            print(f"\x1b[3;1HTICK{tick}", end="", flush=True)
            time.sleep(.320)
        print(f"\x1b[?1049h\x1b[2J\x1b[HGRID{grid.columns}x{grid.lines}", end="")
        print(f"\x1b[2;1HSTART{initial.columns}x{initial.lines}", end="")
        label = f"GRID{grid.columns}x{grid.lines}"
        for col in (4, grid.columns - len(label) - 3):
            print(f"\x1b[6;{col}H\x1b[38;2;255;0;255m{label}\x1b[0m", end="")
        last = grid
    # Move a green bar with the counter so a cached live texture fails too.
    print(f"\x1b[4;1H\x1b[2K\x1b[4;{4 + tick % 32}H\x1b[48;2;0;255;0m  \x1b[0m", end="")
    print(f"\x1b[3;1HTICK{tick}", end="", flush=True)
    for _ in range(8):
        time.sleep(.010)
        if os.get_terminal_size() != grid:
            break
"""
        command = shlex.join([sys.executable, "-c", f"exec({program!r})"])
        reply = client.action("rpc", pid, method="pane.send",
                              params=dict(target=f"t{pid}", text=command, enter=True))
        if "error" in reply:
            raise RuntimeError(reply)
        return client.topology["workspace"]
    finally:
        client.socket.close()


def run(binary, folder, world="flat-2d", *, native_lens=False):
    folder.mkdir(parents=True, exist_ok=False)
    env = checks.isolated_env(folder)
    env.pop("GRAFFITTY_TEST_FLIGHT_LENS", None)
    if world == "flat-3d" and not native_lens:
        env["GRAFFITTY_TEST_FLIGHT_LENS"] = "1"
        (folder / "lens-enabled").touch()
    with (folder / "config/graffitty/client.toml").open("a") as config:
        config.write('cursor_blink="off"\n')
    with checks.PrivateServer(env, folder, "/bin/sh") as private:
        local = json.loads(private.descriptor.read_text())["local"]
        alpha = checks.PrivateClient(local, "Alpha", timeout=30)
        try:
            env["GRAFFITTY_TEST_AWAY"] = alpha.topology["workspace"]
        finally:
            alpha.socket.close()
        env["GRAFFITTY_TEST_HOME"] = prepare_beta(local)
        env["GRAFFITTY_TEST_NARROW"] = prepare_narrow(local)
        env.update(GRAFFITTY_TEST_PANES="2", GRAFFITTY_TEST_GRID_DIR=str(folder))
        with (folder / "app.log").open("w") as log:
            subprocess.run([binary, "--workspace=Beta", f"--plugin={world}", "--bench-workspace",
                            "--bench-fly-away-order", f"--session-connection={private.descriptor}"],
                           env=env, timeout=120, stdout=log, stderr=subprocess.STDOUT, check=True)


def load(folder, name, mode="RGB"):
    with Image.open(folder / f"{name}.png") as image:
        return np.asarray(image.convert(mode)).astype(np.int16)


def ink(a, b):
    """Largest channel difference per pixel."""
    return np.abs(a - b).max(axis=-1)


def check_record(record):
    """The arrival lifted both layers; only the outlines blur."""
    failures = []
    for name, shot in record.items():
        outlines, graph = shot["outlines"], shot["graph"]
        if not shot["show_live"] or outlines is None or graph is None:
            failures.append(f"{name}: outlines and graph must both leave the layer: {shot}")
            continue
        if graph["blur"] != 0:
            failures.append(f"{name}: graph blurred {graph['blur']}")
        if abs(outlines["opacity"] - graph["opacity"]) > 1e-6 or abs(outlines["ratio"] - graph["ratio"]) > 1e-6:
            failures.append(f"{name}: outlines and graph zoom or fade apart: {shot}")
        blurred = name.startswith("mid-") and "noblur" not in name
        if blurred and outlines["blur"] <= .45:
            failures.append(f"{name}: mid-arrival outlines unblurred ({outlines['blur']})")
        if name.startswith("mid-") and not .05 < outlines["opacity"] < .95:
            failures.append(f"{name}: mid-arrival opacity {outlines['opacity']}")
        if name.startswith("land-") and outlines["opacity"] < .9:
            failures.append(f"{name}: landing opacity {outlines['opacity']}")
    return failures


def order(folder, moment="land"):
    """Where graph ink crosses outline ink, the full frame equals graph-only."""
    full, outlines, graph, neither = (load(folder, f"{moment}-{n}") for n in ("full", "outlines", "graph", "neither"))
    overlap = (ink(graph, neither) > 64) & (ink(outlines, neither) > 24)
    count = int(overlap.sum())
    if count < 20:
        return dict(overlap=count), [f"{moment}: graph and outlines overlap on only {count} px"]
    over = float(ink(full, graph)[overlap].mean())
    under = float(ink(full, outlines)[overlap].mean())
    metrics = dict(overlap=count, full_vs_graph_only=over, full_vs_outlines_only=under)
    return metrics, ([] if over < .5 * under else [f"{moment}: outlines draw over the graph: {metrics}"])


def same_mid_backdrop(folder):
    """A translucent wire can change over identical RGB with different alpha."""
    return ink(load(folder, "mid-neither", "RGBA"), load(folder, "mid-noblur-neither", "RGBA")) == 0


def blur(folder):
    """Forcing the depth blur off changes the outlines, never the graph."""
    frames = {f"{b}{n}": load(folder, f"mid{b}-{n}") for b in ("", "-noblur") for n in ("outlines", "graph", "neither")}
    outline_ink = frames["outlines"] - frames["neither"]
    outline_sharp = frames["-nobluroutlines"] - frames["-noblurneither"]
    changed = int((np.abs(outline_ink - outline_sharp).max(axis=-1) > 8).sum())
    # Require identical backgrounds. A small change behind a translucent port
    # can change its composited colour even when the graph is sharp.
    same_backdrop = same_mid_backdrop(folder)
    graph_ink = frames["graph"] - frames["neither"]
    graph_sharp = frames["-noblurgraph"] - frames["-noblurneither"]
    wire = same_backdrop & ((np.abs(graph_ink).max(axis=-1) > 24) | (np.abs(graph_sharp).max(axis=-1) > 24))
    moved = int((np.abs(graph_ink - graph_sharp).max(axis=-1)[wire] > 2).sum())
    metrics = dict(outline_px_changed_by_blur=changed, wire_px=int(wire.sum()), wire_px_changed_by_blur=moved)
    failures = []
    if changed < 50:
        failures.append(f"mid: the depth blur does not reach the outlines: {metrics}")
    if wire.sum() < 50:
        failures.append(f"mid: too little graph ink to judge: {metrics}")
    elif moved:
        failures.append(f"mid: the depth blur changes the graph: {metrics}")
    return metrics, failures


def composite(folder):
    """The full frame keeps the graph sharp too, not only the graph-only frame.
    Away from the glow (a translucent wire shows the glow's blur through it),
    forcing the blur off must not change a wire pixel."""
    f = {n: load(folder, n) for n in ("mid-full", "mid-noblur-full", "mid-graph", "mid-neither",
                                       "mid-outlines", "mid-noblur-outlines", "mid-noblur-neither")}
    backdrop = same_mid_backdrop(folder)
    glow = (ink(f["mid-outlines"], f["mid-neither"]) > 4) | (ink(f["mid-noblur-outlines"], f["mid-noblur-neither"]) > 4)
    wire = backdrop & ~glow & (ink(f["mid-graph"], f["mid-neither"]) > 24)
    moved = int((ink(f["mid-full"], f["mid-noblur-full"])[wire] > 2).sum())
    metrics = dict(wire_px=int(wire.sum()), wire_px_changed_by_blur=moved)
    if wire.sum() < 50:
        return metrics, [f"mid-full: too little graph ink outside the glow: {metrics}"]
    return metrics, ([f"mid-full: the depth blur changes the composited graph: {metrics}"] if moved else [])


def retired_wire(delta):
    # The wire moves with the sheet. Sampling only its old position measures
    # displacement as fading. Check both total ink and bright stroke interiors.
    count = int((delta[0] > 24).sum())
    strength = {t: int(diff.sum()) for t, diff in delta.items()}
    bright = {t: float(np.percentile(diff[diff > 4], 90)) if (diff > 4).any() else 0.
              for t, diff in delta.items()}
    failures = []
    if count < 50:
        failures.append(f"Interrupted arrival lost its graph ({count} wire pixels)")
    for name, values in (("ink", strength), ("brightness", bright)):
        if not (values[50] > values[0] > values[250] > 0 and values[400] == 0):
            failures.append(f"Retired wire {name} must rise, recede and disappear: {values}")
    return dict(wire_px=count, wire_ink=strength, wire_brightness=bright), failures


def retirement(folder):
    """Only the retired graph changes between each pair of frozen frames."""
    delta = {t: ink(load(folder, f"retire-{t}-full"), load(folder, f"retire-{t}-hidden"))
             for t in (0, 50, 250, 400)}
    metrics, failures = retired_wire(delta)
    approach = ink(load(folder, "approach-outlined"), load(folder, "approach-plain"))
    outlines = {t: ink(load(folder, f"retire-{t}-hidden"), load(folder, f"retire-{t}-plain"))
                for t in delta}
    visible = approach > 10
    overlap = int((visible & (outlines[0] > 10)).sum())
    if overlap < 50 or overlap < 0.95 * int(visible.sum()):
        failures.append(f"Outline jumped on interruption ({overlap}/{visible.sum()} overlapping pixels)")
    strength = {t: int(diff.sum()) for t, diff in outlines.items()}
    if not (strength[50] > strength[0] > strength[250] > 0 and strength[400] == 0):
        failures.append(f"Retired outlines must brighten, recede and disappear: {strength}")
    return dict(metrics, outline_overlap=overlap, outline_ink=strength), failures


def shade_runs(frame):
    """Sample the interiors of the three ░ runs in each fixed Beta pane."""
    h, w = frame.shape[:2]
    result = {}
    for side, start in (("left", .191), ("right", .577)):
        for run, dx, y, width in (("opaque", .004, .258, .024),
                                  ("translucent", .068, .258, .025),
                                  ("dim", .004, .318, .057)):
            x = start + dx
            result[f"{side}-{run}"] = frame[round(h*y):round(h*(y+.013)),
                                              round(w*x):round(w*(x+width))].copy()
    return result


def check_shades(runs, tinted):
    """A single disappearing row must fail even if the whole prompt median passes."""
    reference = {
        "left-opaque": (48, 52, 73), "left-translucent": (52, 50, 74), "left-dim": (45, 41, 51),
        "right-opaque": (32, 46, 69), "right-translucent": (35, 38, 47), "right-dim": (37, 40, 47),
    } if tinted else {
        f"{side}-{run}": rgb for side in ("left", "right")
        for run, rgb in (("opaque", (76, 69, 78)), ("translucent", (141, 141, 143)), ("dim", (90, 56, 61)))
    }
    metrics, failures = {}, []
    for key, rgb in reference.items():
        live = runs["live"][key]
        baseline = np.median(live, axis=(0, 1))
        if live.shape[0] * live.shape[1] < 64 or np.max(np.abs(baseline[:3] - rgb)) > 3:
            failures.append(f"{key}: missing expected live shade {rgb}, got {baseline}")
        metrics[key] = {"live": baseline.tolist()}
        for name in ("departure", "cached", "first-motion"):
            delta = ink(live, runs[name][key])
            stable = float(np.mean(delta <= 2))
            metrics[key][name] = stable
            # The first moving sample can already contain displaced pieces.
            if stable < (.70 if name == "first-motion" else .99):
                failures.append(f"{key}: {stable:.1%} of shade pixels stayed stable at {name}")
    return metrics, failures


def departure_colors(folder):
    """At clock zero the two pane interiors must keep their live RGBA values."""
    samples = {}
    prompts = {}
    strips = {}
    runs = {}
    for name in ("live", "departure", "cached"):
        with Image.open(folder / f"color-{name}.png") as image:
            frame = np.asarray(image.convert("RGBA")).astype(np.int16)
        h, w = frame.shape[:2]
        runs[name] = shade_runs(frame)
        # The status cards sit above the title bars. They must neither appear
        # nor disappear when the live workspace becomes a captured layer.
        strips[name] = frame[h // 10:h * 9 // 40]
        # Include glyph edges. Empty cells alone miss a switch from linear
        # ink projection to ordinary source-over in the flight snapshot.
        prompts[name] = frame[h * 25 // 100:h * 35 // 100, w * 18 // 100:w * 40 // 100]
        # Sample below the prompt in each fixture pane, clear of glow and wires.
        samples[name] = np.stack([
            frame[h * 36 // 100:h * 44 // 100, w * x // 100:w * (x + 10) // 100]
            for x in (28, 65)
        ])
    failures = []
    metrics = {}
    # A blank prompt would make every percentile pass. Include both sides
    # of a moved glyph edge, even when only one frame has ink there.
    background = np.median(prompts["live"], axis=(0, 1))
    live_ink = ink(prompts["live"], background) > 24
    if live_ink.sum() < 64:
        failures.append("Departure fixture has too little visible terminal ink")
    # A plain shell prompt must not silently stand in for the colour fixture.
    with Image.open(folder / "color-first-motion.png") as image:
        moving = np.asarray(image.convert("RGBA")).astype(np.int16)
    runs["first-motion"] = shade_runs(moving)
    metrics["shades"], shade_failures = check_shades(runs, (folder / "lens-enabled").exists())
    failures.extend(shade_failures)
    region = moving[h * 25 // 100:h * 35 // 100, w * 18 // 100:w * 40 // 100]
    # Some pieces already move at 120 Hz. Most of each solid run must
    # still have the same colour as the terminal before the switch.
    motion_delta = ink(prompts["live"], region)
    metrics["first-motion"] = dict(prompt_median=float(np.median(motion_delta[live_ink])))
    if metrics["first-motion"]["prompt_median"] > 2:
        failures.append("Terminal colours jumped on the first moving frame")
    for name, sample in samples.items():
        delta = ink(samples["live"], sample)
        metrics[name] = dict(rgba=np.median(sample, axis=(1, 2)).tolist(),
                             p99=int(np.percentile(delta, 99)))
        strip_delta = ink(strips["live"], strips[name])
        metrics[name]["strip_p99"] = int(np.percentile(strip_delta, 99))
        if metrics[name]["strip_p99"] > 2:
            failures.append(f"{name}: status strip changed at departure: {metrics[name]}")
        delta = ink(prompts["live"], prompts[name])
        visible = live_ink | (ink(prompts[name], background) > 24)
        metrics[name]["prompt_pixels"] = int(visible.sum())
        metrics[name]["prompt_p99"] = int(np.percentile(delta[visible], 99)) if visible.any() else 0
        if metrics[name]["prompt_p99"] > 2:
            failures.append(f"{name}: terminal ink changed at departure: {metrics[name]}")
        if metrics[name]["p99"] > 1:
            failures.append(f"{name}: pane colour changed at departure: {metrics[name]}")
    return metrics, failures


def mask_mismatch(first, second):
    # Allow a one-pixel antialiasing shift. Measure both directions
    # so a vanished line and an extra line are equally visible.
    def unmatched(a, b):
        padded = np.pad(b, 1)
        near = np.logical_or.reduce([padded[y:y+a.shape[0], x:x+a.shape[1]]
                                     for y in range(3) for x in range(3)])
        return float((a & ~near).sum() / a.sum())
    return max(unmatched(first, second), unmatched(second, first))


def resized_pixels(assembled, live):
    """The grid labels stay put while the green counter marker moves."""
    if assembled.shape != live.shape:
        return {}, ["Resized landing frame size changed"]
    metrics, failures = {}, []
    def marker_x(frame):
        r, g, b = frame.transpose(2, 0, 1)
        xs = np.nonzero((g > 64) & (g > r * 2) & (g > b * 2))[1]
        return float(np.median(xs)) if xs.size >= 32 else None

    before, after = marker_x(assembled), marker_x(live)
    if before is None or after is None:
        failures.append("Missing painted PTY counter marker")
    elif abs(after - before) < 3:
        failures.append("Painted PTY counter stayed frozen at landing")
    height, width = live.shape[:2]
    rows = slice(height // 5, height // 3)
    edge = width // 4
    for side, cols in (("left", slice(None, edge)), ("right", slice(-edge, None))):
        masks, shades = [], []
        for frame in (assembled, live):
            patch = frame[rows, cols]
            r, g, b = patch.transpose(2, 0, 1)
            # The tilted fixture dims the far label almost to black.
            # Its red and blue still exceed green, unlike the grey background.
            masks.append((r > g) & (b > g + 8) & (g < 24))
            if masks[-1].any():
                shades.append(np.median(patch[masks[-1]], axis=0))
        if min(int(mask.sum()) for mask in masks) < 64:
            failures.append(f"{side} resized grid label missing")
            continue
        if np.max(np.abs(shades[0] - shades[1])) > 3:
            failures.append(f"{side} resized label color changed at landing")
        fraction = mask_mismatch(*masks)
        metrics[side] = fraction
        if fraction > .10:
            failures.append(f"{side} resized label changed at landing ({fraction:.1%} unmatched ink)")
    return metrics, failures


def handoff_ink(assembled, live):
    """Compare the stationary Beta prompts across the snapshot-to-live handoff."""
    if assembled.shape != live.shape:
        return {}, ["Landing frame size changed"]
    h, w = live.shape[:2]
    metrics, failures = {}, []
    for side, start in (("left", .18), ("right", .566)):
        crop = np.s_[round(h * .25):round(h * .35), round(w * start):round(w * (start + .22))]
        masks = []
        for frame in (assembled, live):
            prompt = frame[crop]
            masks.append(ink(prompt, np.median(prompt, axis=(0, 1))) > 24)
        if min(int(mask.sum()) for mask in masks) < 64:
            failures.append(f"{side} landing prompt has insufficient ink")
            continue
        fraction = mask_mismatch(*masks)
        metrics[side] = fraction
        if fraction > .10:
            failures.append(f"{side} prompt changed at landing ({fraction:.1%} unmatched ink)")
    return metrics, failures


def handoff_shades(assembled, live):
    """The occupancy mask cannot detect a hue shift inside an opaque glyph."""
    if assembled.shape != live.shape:
        return ["Landing frame size changed"]
    failures = []
    assembled_shades = shade_runs(assembled)
    for key, reference in shade_runs(live).items():
        delta = ink(assembled_shades[key], reference)
        if not delta.size or (delta <= 2).mean() < .99:
            failures.append(f"{key} shade changed at landing")
    return failures


def resized_handoff(record):
    """A changing clock may advance while the resized heading stays put."""
    if not record:
        return ["Missing narrow session flight"]
    width, height = record["live"]
    failures = []
    initial = record.get("initial", [])
    start = re.fullmatch(r"START([1-9][0-9]*)x([1-9][0-9]*)", initial[0]) if len(initial) == 2 else None
    if (not start or initial[0] != initial[1] or int(start[1]) >= width or int(start[2]) >= height
            or record.get("alternate") is not True or record["captured"] != record["live"]):
        failures.append(f"Narrow session landed on the wrong grid: {record}")
    if any(type(record.get(key)) is not int or record[key] < minimum
           for key, minimum in (("grace_ms", 150), ("resizes", 0))):
        failures.append(f"Missing resize evidence or early full-screen capture: {record}")
    # On a busy machine the handler may already have updated the title by
    # capture time. The counter must still advance before ink becomes visible.
    before_label, before_tick = record["before"]
    if not start or before_label not in (f"GRID{start[1]}x{start[2]}", f"GRID{width}x{height}"):
        failures.append(f"Unexpected initial snapshot: {record}")
    prior = re.fullmatch(r"TICK([0-9]+)", before_tick)
    first = re.fullmatch(r"TICK([0-9]+)", record["first_tick"])
    if not prior or not first or int(first[1]) <= int(prior[1]) or record["first_tick"] != record["ticks"][0]:
        failures.append(f"Incoming ink did not refresh exactly at first visibility: {record}")
    if record["labels"] != [f"GRID{width}x{height}"] * 2:
        failures.append(f"PTY redraw missed the snapshot: {record}")
    ticks = [re.fullmatch(r"TICK([0-9]+)", s) for s in record["ticks"]]
    if len(ticks) != 2 or not all(ticks) or int(ticks[1][1]) <= int(ticks[0][1]):
        failures.append(f"PTY output did not advance during arrival: {record}")
    return failures


def graph_parts(mask):
    """The Send wire and its socket share a tint. Separate the dots by thickness."""
    # Restrict the morphology to the occupied rectangle, padding its edges
    # so a thin stroke at the edge cannot turn into a filled socket.
    sockets = np.zeros_like(mask)
    y, x = np.nonzero(mask)
    if len(x):
        crop = np.s_[y.min():y.max() + 1, x.min():x.max() + 1]
        image = Image.fromarray(np.pad(mask[crop].astype(np.uint8), 5))
        # Beta's 800-point viewport is captured at either 1x or 2x.
        core = image.filter(ImageFilter.MinFilter(7 if mask.shape[0] >= 1200 else 5))
        dots = np.asarray(core.filter(ImageFilter.MaxFilter(11)))[5:-5, 5:-5]
        sockets[crop] = mask[crop] & (dots != 0)
    return {"wire": mask & ~sockets, "socket": sockets}


def handoff_graph(folder, assembled, live):
    """Keep graph ink across the snapshot release and the next six live draws."""
    hidden = load(folder, "handoff-hidden")
    if hidden.shape != assembled.shape:
        return {}, ["Graph handoff reference resized"]
    reference = ink(assembled, hidden) > 64
    y, x = np.nonzero(reference)
    if len(x) < 50:
        return {}, ["Missing graph ink on the assembled landing sheet"]
    # A one-pixel antialiasing shift is allowed at the live handoff.
    h, w = reference.shape
    target = assembled[y, x]
    # Learn wire and socket colors from the isolated graph. Search the whole
    # column between the two panes, including room for displaced copies.
    margin = max(2, w // 10)
    region = np.s_[:, max(0, x.min() - margin):min(w, x.max() + margin + 1)]
    # Match the same per-channel distance as the snapshot check even when
    # antialiasing moves a channel across a quantization boundary.
    palette = np.unique(target, axis=0)

    def graph_mask(frame):
        pixels = frame[region]
        changed = ink(pixels, hidden[region]) > 64
        # Neutral antialiasing belongs to the reference stroke only. Away
        # from it, prompt glyphs share those grays with the socket fringe.
        changed &= reference[region] | (np.ptp(pixels, axis=2) > 32)
        colors, inverse = np.unique(pixels[changed], axis=0, return_inverse=True)
        near = np.zeros(len(colors), dtype=bool)
        for start in range(0, len(colors), 256):
            batch = colors[start:start + 256]
            near[start:start + 256] = (ink(batch[:, None], palette) < 32).any(axis=1)
        changed[changed] = near[inverse.ravel()]
        return graph_parts(changed)

    final = load(folder, "handoff-live-6")
    if final.shape != assembled.shape:
        return {}, ["Graph handoff resized on live frame 6"]
    settled = graph_mask(final)
    scores, failures = {}, []
    for part, mask in graph_parts(reference[region]).items():
        if mask.sum() < 50:
            failures.append(f"Missing {part} ink on the assembled landing sheet")
        if settled[part].sum() < 50:
            failures.append(f"Missing {part} ink on the settled live frame")
    for i in range(7):
        frame = live if i == 0 else final if i == 6 else load(folder, f"handoff-live-{i}")
        if frame.shape != assembled.shape:
            failures.append(f"Graph handoff resized on live frame {i}")
            continue
        matched = np.zeros(len(x), dtype=bool)
        for dy in (-1, 0, 1):
            for dx in (-1, 0, 1):
                sample = frame[(y + dy).clip(0, h - 1), (x + dx).clip(0, w - 1)]
                matched |= ink(sample, target) < 32
        scores[i] = float(matched.mean())
        if scores[i] < .95:
            failures.append(f"Graph ink lost on live frame {i}: {scores[i]:.1%} retained")
        current = settled if i == 6 else graph_mask(frame)
        for part, mask in current.items():
            if mask.sum() < 50:
                failures.append(f"Missing {part} ink on live frame {i}")
            elif settled[part].any():
                unmatched = mask_mismatch(mask, settled[part])
                if unmatched > .05:
                    failures.append(f"{part} mask changed on live frame {i}: {unmatched:.1%} unmatched ink")
    return scores, failures


def verify(folder, godot=None, renderer=None):
    record = json.loads((folder / "fly-away-order.json").read_text())
    failures = check_record(record["shots"])
    failures.extend(resized_handoff(record.get("resized")))
    if record["kept_zoomed"] < 1:
        failures.append("Interrupted Fly Away lost every full-window zoom layer")
    if renderer and record["renderer"] != renderer:
        failures.append(f"built for {record['renderer']}, expected {renderer}")
    order_metrics, order_failures = order(folder)
    mid_metrics, mid_failures = order(folder, "mid")
    blur_metrics, blur_failures = blur(folder)
    composite_metrics, composite_failures = composite(folder)
    retire_metrics, retire_failures = retirement(folder)
    colors, color_failures = departure_colors(folder)
    failures.extend(color_failures)
    assembled, live = load(folder, "handoff-assembled"), load(folder, "handoff-live")
    graph_retained, graph_failures = handoff_graph(folder, assembled, live)
    failures.extend(graph_failures)
    handoff, landing_failures = handoff_ink(assembled, live)
    failures.extend(handoff_shades(assembled, live))
    failures.extend(landing_failures)
    grid_pixels, grid_failures = resized_pixels(load(folder, "resized-assembled"), load(folder, "resized-live"))
    failures.extend(grid_failures)
    summary = dict(resized_unmatched=grid_pixels, resized=record.get("resized"), handoff_unmatched=handoff, colors=colors, retirement=retire_metrics, renderer=record["renderer"], order=order_metrics, mid_order=mid_metrics, blur=blur_metrics,
                   composite=composite_metrics, kept_zoomed=record["kept_zoomed"], graph_retained=graph_retained,
                   failures=failures + order_failures + mid_failures + blur_failures + composite_failures + retire_failures)
    if godot:
        summary["godot"] = json.loads((Path(godot) / "graph-order.json").read_text())
    (folder / "fly-away-order-result.json").write_text(json.dumps(summary, indent=2) + "\n")
    print(json.dumps(summary, indent=2))
    if summary["failures"]:
        raise SystemExit("Fly Away order failed:\n" + "\n".join(summary["failures"]))
    print(f"PASS graph over blurred outlines on {order_metrics['overlap']} px "
          f"({order_metrics['full_vs_graph_only']:.1f} vs {order_metrics['full_vs_outlines_only']:.1f}); "
          f"blur changed {blur_metrics['outline_px_changed_by_blur']} outline px, "
          f"{blur_metrics['wire_px_changed_by_blur']}/{blur_metrics['wire_px']} wire px "
          f"({composite_metrics['wire_px_changed_by_blur']}/{composite_metrics['wire_px']} composited) on {summary['renderer']}")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--native-lens", action="store_true", help="Use the app lens instead of the tilted Flat 3D fixture")
    parser.add_argument("--world", choices=("flat-2d", "flat-3d"), default="flat-2d")
    parser.add_argument("--gpui", type=Path, default=checks.ROOT / "target/release/graffitty-gpui")
    parser.add_argument("--evidence", type=Path, required=True)
    parser.add_argument("--godot", type=Path, help="Godot graph-order evidence directory")
    parser.add_argument("--renderer", choices=("wgpu", "metal"), default="wgpu", help="renderer the binary must report")
    parser.add_argument("--verify-only", action="store_true", help="re-check an existing evidence directory")
    args = parser.parse_args()
    os.environ.setdefault("GRAFFITTY_TEST_SERVER", str(checks.ROOT / "target/release/gft"))
    if not args.verify_only:
        run(args.gpui.resolve(), args.evidence.resolve(), args.world, native_lens=args.native_lens)
    verify(args.evidence.resolve(), args.godot, args.renderer)


if __name__ == "__main__":
    main()
