"""Reproducible GPUI large-graph tab Push/Pull performance experiment (macOS).

Measures real `Desktop::select` Push/Pull tab switches between a 12-pane
agent-graph tab (default 10 / 100 / 300 edges) and a companion tab using the
release `terminal-bench` offscreen harness (`--bench-workspace`). Each edge
count runs against an isolated private server and XDG config/state directory so
the user's live session and settings are never modified.

Build release binaries once:
    cargo build --release -p graffitty-gpui --features terminal-bench -p graffitty-cli

Run experiment:
    uv run --no-project --with websocket-client --with pillow python tests/gpui/graph_tab_push_bench.py --evidence <new-dir>

Zoom A/B: `--zoom 0.45` replaces the grid fit (16 panes: 0.45, 17: 0.36), so
pane count and zoom vary separately:
    ... graph_tab_push_bench.py --evidence <new-dir> --panes 17 --zoom 0.45

Receipt markers only (no timing): four return wires into one input, each with a
synthetic received queue, captured at 4.6x and 0.45x with `receipts.json`:
    ... graph_tab_push_bench.py --evidence <new-dir> --receipt-markers

Graph pulse only (no timing): three synthetic delivery statuses on the same graph
captured at fixed ages (`GRAFFITTY_TEST_GRAPH_PULSE`), then checked against
the pulse-free base by `graph_pulse_pixels.py` (`pulse-sent/`, `pulse-codex/`, `pulse-received/`):
    ... graph_tab_push_bench.py --evidence <new-dir> --graph-pulse

Android text path A/B (offline, not a device result): `--direct-text`
paints terminals on shipped Android's direct path (no retained ink) with
(`motion`) or without (`static`) the motion glyph density. `off` is the macOS
path. Each mode runs in its own `edges-N-<mode>` folder; the trace must prove
its path ran (`validate_direct_text`):
    ... graph_tab_push_bench.py --evidence <new-dir> --direct-text off,motion,static

Self-test (no binaries): ... graph_tab_push_bench.py --self-test

Push/Pull zooms and fades the live tabs; only Fly session switches use
snapshots. One pane on each tab prints a tick every 30 ms, and every timed
switch must show (`validate_live_transitions`):
- no snapshot or capture, and no frame held for one;
- every pane painted from its live frame;
- both ticking panes updating mid-flight;
- the graph painted every frame in flight with one wire count.
Frame timing on the large graph is reported, not judged.
"""
import argparse
import json
import math
import os
from pathlib import Path
import statistics
import subprocess
import sys
import time

from PIL import Image, ImageDraw

import graph_pulse_pixels
import screen_checks as checks

DEFAULT_EDGES = (10, 100, 300)
DEFAULT_PANES = 12
DEFAULT_ROUNDS = 3
PORTS = ("send", "read", "turn_completed")
DIRECT_TEXT = ("off", "motion", "static")


def deterministic_edges(pane_ids, count):
    """Return `count` deterministic directed `(src, dst, port)` triples.

    Uses cross-grid strides and rotates through all three built-in agent ports
    so even small edge counts span rows/columns with distinct wire colors.
    """
    n = len(pane_ids)
    capacity = n * (n - 1) * len(PORTS)
    if count < 1 or count > capacity:
        raise ValueError(f"Edge count {count} out of range 1..={capacity} for {n} panes")
    # Stride order mixes horizontal, diagonal, and cross-row hops deterministically.
    strides = sorted(range(1, n), key=lambda s: ((s * 5) % n, s))
    edges = []
    seen = set()
    for port_offset in range(len(PORTS)):
        for step in strides:
            for i in range(n):
                port = PORTS[(i + port_offset) % len(PORTS)]
                triple = (pane_ids[i], pane_ids[(i + step) % n], port)
                if triple in seen:
                    continue
                seen.add(triple)
                edges.append(triple)
                if len(edges) == count:
                    return edges
    raise RuntimeError(f"Failed to generate {count} unique edges")


WIRE_BACKGROUND_NEGATIVES = (
    (36, 40, 48),    # workspace canvas
    (39, 43, 51),    # pane fill
    (32, 36, 44),    # chrome / tab bar
    (22, 25, 31),    # dark shadow
    (139, 147, 161), # muted UI label
    (136, 144, 158), # muted UI label edge
    (198, 160, 246), # lavender UI accent
    (220, 200, 80),  # yellow terminal ink
    (240, 240, 240), # white text
    (0, 0, 0),
)
WIRE_PALETTE = (
    (142, 202, 255), # Read #8ecaff
    (137, 221, 189), # Send #89ddbd
    (123, 216, 143), # Turn completed #7bd88f
)


def is_wire_pixel(r, g, b):
    """Detect foreground built-in wire ink tolerant to dimming/fade while rejecting slate UI/bg."""
    if g <= r or b <= r:
        return False
    # Green/teal wires (Send #89ddbd, Turn completed #7bd88f), full through 22% dimmed/faded.
    if g - r >= 12 and g >= b - 10 and g >= 56:
        return True
    # Sky-blue wires (Read #8ecaff), requiring chroma above slate bg (36,40,48) and muted UI grey.
    if b - r >= 24 and g - r >= 11 and (b - r) * 4 >= b and b >= 70:
        return True
    return False


def verify_wire_classifier():
    """Guard against background/UI false positives and faded-wire false negatives."""
    bg = WIRE_BACKGROUND_NEGATIVES[0]
    for rgb in WIRE_BACKGROUND_NEGATIVES:
        if is_wire_pixel(*rgb):
            raise AssertionError(f"Negative control pixel falsely classified as wire: {rgb}")
    for wire in WIRE_PALETTE:
        for alpha in (1.0, 0.5, 0.3, 0.22):
            blended = tuple(round(bg[i] * (1.0 - alpha) + wire[i] * alpha) for i in range(3))
            if not is_wire_pixel(*blended):
                raise AssertionError(f"Faded wire {wire} at alpha={alpha} ({blended}) missed")


def count_wire_pixels(image_path, excluded_rects=()):
    """Count visible foreground wire-colored pixels outside `excluded_rects`."""
    with Image.open(image_path) as raw:
        image = raw.convert("RGB")
    width, height = image.size
    if excluded_rects:
        draw = ImageDraw.Draw(image)
        margin = 4
        for x, y, w, h in excluded_rects:
            x0 = max(0, math.floor(x) - margin)
            y0 = max(0, math.floor(y) - margin)
            x1 = min(width - 1, math.ceil(x + w) + margin)
            y1 = min(height - 1, math.ceil(y + h) + margin)
            if x1 >= x0 and y1 >= y0:
                draw.rectangle((x0, y0, x1, y1), fill=(0, 0, 0))
    colors = image.getcolors(maxcolors=width * height)
    if colors is None:
        raise RuntimeError(f"Unexpected color overflow while inspecting {image_path}")
    return sum(n for n, rgb in colors if is_wire_pixel(*rgb))


def validate_visible_graph(folder, expected_panes, expected_edges, trace):
    """Verify graph edges exist structurally and render visibly in captures."""
    verify_wire_classifier()
    validated = trace.get("graph_validated") or {}
    if validated.get("server_edges") != expected_edges:
        raise RuntimeError(f"Expected {expected_edges} server edges, got {validated}")
    for key in ("settled_non_empty", "departure_non_empty", "arrival_non_empty"):
        if not validated.get(key):
            raise RuntimeError(f"Graph validation flag {key} was false in {folder}")

    rects = json.loads((folder / "graph-settled.json").read_text())
    if len(rects) != expected_panes or len(set(map(tuple, rects))) != expected_panes:
        raise RuntimeError(f"Expected {expected_panes} distinct panes, got {len(rects)}")

    settled_px = count_wire_pixels(folder / "graph-settled.png", excluded_rects=rects)
    if settled_px < 40:
        raise RuntimeError(
            f"Graph wires not visibly rendered in {folder / 'graph-settled.png'} "
            f"({settled_px} wire pixels in pane gaps)"
        )
    push_px = count_wire_pixels(folder / "push-mid.png")
    pull_px = count_wire_pixels(folder / "pull-mid.png")
    if push_px < 20 or pull_px < 20:
        raise RuntimeError(
            f"Graph wires missing during Push/Pull transition in {folder} "
            f"(push_px={push_px}, pull_px={pull_px})"
        )
    return {"settled": settled_px, "push_mid": push_px, "pull_mid": pull_px}


RECEIPT_ZOOMS = (4.6, 0.45)


def receipt_rect(index):
    """Target at the left; sources stacked to its right return into its input."""
    return [-300, 40, 360, 200] if index == 0 else [260, -420 + index * 230, 360, 200]


# Prints a tick every 30 ms, so a pane's frame changes mid-flight.
TICKER = "i=0; while :; do i=$((i+1)); printf '\\033[53mtick %s\\033[0m\\n' \"$i\"; sleep 0.03; done"
# Mid-flight frames each ticking pane must paint (a switch lasts 420 ms).
MIN_TICKS = 2


def prepare_graph_workspace(private, pane_count, edge_count, receipts=False, tiled=False, tickers=False, overlap=False):
    """Create a 2-tab workspace: Tab 1 has `pane_count` agent panes + `edge_count` edges.

    `tiled`: keep the server's tiles in Main View instead of a free grid
    (graph_dock_toggle_bench.py). `tickers`: start `TICKER` in one pane of
    each tab and return `(graph tab pane, other tab pane)`.
    """
    local = json.loads(private.descriptor.read_text())["local"]

    def connect():
        return checks.PrivateClient(local, "Alpha", timeout=30)

    client = connect()
    try:
        first_pane = client.topology["panes"][0]["id"]
        graph_tab = client.topology["panes"][0]["tab"]
        for _ in range(pane_count - 1):
            reply = client.action("create", first_pane, kind="pane")
            if "created" not in reply:
                raise RuntimeError(f"Failed to create pane: {reply}")
        tab_reply = client.action("create", first_pane, kind="tab")
        if "created" not in tab_reply:
            raise RuntimeError(f"Failed to create companion tab: {tab_reply}")
    finally:
        client.socket.close()

    time.sleep(0.8)

    client = connect()
    try:
        state = client.topology["workspace_state"]
        tab_key = str(graph_tab)
        tab_layout = state["layout"]["tabs"][tab_key]
        tab_layout.update(enabled=tiled, physics=False)
        if len(tab_layout["windows"]) != pane_count:
            raise RuntimeError(
                f"Expected {pane_count} panes on tab {graph_tab}, got {len(tab_layout['windows'])}"
            )
        columns = math.ceil(math.sqrt(pane_count))
        rows = math.ceil(pane_count / columns)
        order = sorted(int(window["key"][1:]) for window in tab_layout["windows"])
        for i, window in enumerate([] if tiled else tab_layout["windows"]):
            if receipts:
                window["rect"] = receipt_rect(order.index(int(window["key"][1:])))
                continue
            window["rect"] = [
                454 + (i % columns - columns / 2) * (430 if overlap else 568),
                231 + (i // columns - rows / 2) * 334,
                530,
                292,
            ]
        edit = dict(op="tab", tab=graph_tab, layout=tab_layout, settings=dict(area=checks.AREA))
        reply = client.action("workspace_edit", first_pane, expected_revision=state["revision"], edit=edit)
        if "error" in reply:
            raise RuntimeError(f"workspace_edit failed: {reply}")

        graph_panes = sorted(p["id"] for p in client.topology["panes"] if p["tab"] == graph_tab)
        if len(graph_panes) != pane_count:
            raise RuntimeError(f"Expected {pane_count} panes in tab {graph_tab}, got {graph_panes}")

        # Seed short deterministic terminal output so every pane has a painted frame.
        for pane in client.topology["panes"]:
            pid = pane["id"]
            send = client.action(
                "rpc",
                pid,
                method="pane.send",
                params=dict(target=f"t{pid}", text=f"printf 'graph-bench pane t{pid}\\n'", enter=True),
            )
            if "error" in send:
                raise RuntimeError(f"pane.send failed for t{pid}: {send}")
        live = None
        if tickers:
            other = next(p["id"] for p in client.topology["panes"] if p["tab"] != graph_tab)
            live = (graph_panes[-1], other)
            for pid in live:
                send = client.action(
                    "rpc", pid, method="pane.send", params=dict(target=f"t{pid}", text=TICKER, enter=True)
                )
                if "error" in send:
                    raise RuntimeError(f"ticker pane.send failed for t{pid}: {send}")

        # Register graph-tab panes as built-in codex agents and connect deterministic edges.
        for pid in graph_panes:
            reg = client.action(
                "rpc",
                pid,
                method="agent.event",
                params=dict(provider="codex", event="SessionStart", session_id=f"bench-t{pid}"),
            )
            if "error" in reg:
                raise RuntimeError(f"agent.event failed for t{pid}: {reg}")

        edges = (
            [(src, graph_panes[0], "turn_completed") for src in graph_panes[1:]]
            if receipts
            else deterministic_edges(graph_panes, edge_count)
        )
        for src, dst, port in edges:
            conn = client.action(
                "rpc",
                first_pane,
                method="graph.connect",
                params={"from": f"t{src}", "to": f"t{dst}", "from_port": port, "to_port": "in"},
            )
            if "error" in conn:
                raise RuntimeError(f"graph.connect {src}->{dst} ({port}) failed: {conn}")

        listed = client.action("rpc", first_pane, method="graph.list", params={})
        actual_edges = len(listed.get("result", {}).get("edges", []))
        if actual_edges != edge_count:
            raise RuntimeError(f"Expected {edge_count} edges on server, got {actual_edges}")
    finally:
        client.socket.close()

    time.sleep(0.8)
    return live


def validate_live_transitions(trace):
    """Every timed switch zoomed and faded live components (module docstring)."""
    problems = []
    directions = {switch["direction"] for switch in trace["switches"]}
    if directions != {"push", "pull"}:
        problems.append(f"missing bidirectional profile, recorded {sorted(directions)}")
    for switch in trace["switches"]:
        name = f"round {switch['round']} {switch['direction']}"
        live = switch["live"]
        if live["flight_frames"] < 6:
            problems.append(f"{name}: only {live['flight_frames']} in-flight frames, need at least six")
        held = [f["frame"] for f in switch["frames"] if f["wait_reason"] == "clock"]
        if switch["snapshots"] or live["snapshots"]:
            problems.append(f"{name}: snapshots {live['snapshots']}")
        if held:
            problems.append(f"{name}: held with every scene drawn (capture wait) at frames {held}")
        if live["stale_panes"]:
            problems.append(f"{name}: {live['stale_panes']} pane paints not from the live frame")
        if not live["flight_frames"] or min(live["painted_panes"]) == 0:
            problems.append(f"{name}: layers painted no panes in flight {live['painted_panes']}")
        if min(live["ticker_frames"]) < MIN_TICKS:
            problems.append(f"{name}: ticking panes painted {live['ticker_frames']} frames in flight, outgoing/incoming")
        if live["graph_missing_frames"] or len(live["graph_wires"]) != 1 or live["graph_wires"][0] < 1:
            problems.append(
                f"{name}: graph not stable in flight (wires {live['graph_wires']}, "
                f"{live['graph_missing_frames']} frames without it)"
            )
    if problems:
        raise RuntimeError("Push/Pull did not zoom live components:\n" + "\n".join(problems))


def parse_direct_text(value):
    """Comma-separated `--direct-text` modes, in order, each once."""
    modes = [part.strip() for part in value.split(",") if part.strip()]
    unknown = [m for m in modes if m not in DIRECT_TEXT]
    if not modes or unknown or len(set(modes)) != len(modes):
        raise ValueError(f"--direct-text takes distinct modes from {','.join(DIRECT_TEXT)}, not {value!r}")
    return modes


def run_folder(evidence, edge_count, mode, modes):
    """`edges-N` for the default macOS-only run, `edges-N-<mode>` in an A/B."""
    return evidence / (f"edges-{edge_count}" if modes == ["off"] else f"edges-{edge_count}-{mode}")


def validate_direct_text(trace, mode):
    """The app ran the requested terminal path (`direct_evidence` in graph_tab_push.rs)."""
    evidence = trace.get("direct_text")
    if not evidence or evidence.get("mode") != mode:
        raise RuntimeError(f"trace ran direct text {evidence and evidence.get('mode')!r}, expected {mode!r}")
    if not evidence["ok"]:
        raise RuntimeError(f"direct text {mode} did not run as requested:\n" + "\n".join(evidence["failures"]))


def metric_stats(values):
    if not values:
        return None
    ordered = sorted(values)
    p95_idx = max(0, math.ceil(0.95 * len(ordered)) - 1)
    return {
        "median": round(statistics.median(ordered), 3),
        "p95": round(ordered[p95_idx], 3),
    }


def summarize_trace(trace, wire_pixels):
    switches = trace["switches"]

    def for_direction(direction=None):
        subset = [s for s in switches if direction is None or s["direction"] == direction]
        frames = [f for s in subset for f in s["frames"]]
        out = {
            "switches": len(subset),
            "frames": len(frames),
            # Ready latency: the clock runs after this draw (it may still show phase 0).
            "time_to_first_animated_frame_ms": metric_stats(
                [s["time_to_first_animated_frame_ms"] for s in subset]
            ),
            # Motion latency: the first frame drawn past phase 0.
            "time_to_first_moving_frame_ms": metric_stats(
                [
                    s["time_to_first_moving_frame_ms"]
                    for s in subset
                    if s["time_to_first_moving_frame_ms"] is not None
                ]
            ),
            # Switches with no frame past phase 0; their motion latency is missing.
            "switches_without_movement": sum(
                1 for s in subset if s["time_to_first_moving_frame_ms"] is None
            ),
            "frames_before_moving": metric_stats([s["frames_before_moving"] for s in subset]),
            "waiting_frames": metric_stats([s["waiting_frames"] for s in subset]),
            "cpu_ms": metric_stats([f["cpu_ms"] for f in frames]),
            "draw_ms": metric_stats([f["draw_ms"] for f in frames]),
            "paint_ms": metric_stats([f["paint_ms"] for f in frames]),
            "submit_ms": metric_stats([f["submit_ms"] for f in frames]),
            "ink_captures_per_switch": metric_stats([s["total_ink_captures"] for s in subset]),
            "total_ink_captures": sum(s["total_ink_captures"] for s in subset),
            "total_snapshots": sum(s["snapshots"] for s in subset),
            # Frames over one 120 Hz frame (8.33 ms): reported, not judged.
            "over_budget_frames": sum(s["over_budget_frames"] for s in subset),
            "ticker_frames_min": min((min(s["live"]["ticker_frames"]) for s in subset), default=None),
            "direct_paints_per_switch": metric_stats([s["direct_paints"] for s in subset]),
            "motion_paints_per_switch": metric_stats([s["motion_paints"] for s in subset]),
            "flight_motion_frames_per_switch": metric_stats([s["flight_motion_frames"] for s in subset]),
        }
        if frames and "wgpu_paint" in frames[0]:
            for phase in ("wgpu_paint", "wgpu_submit", "wgpu_passes_paint", "wgpu_passes_submit"):
                out[phase] = {
                    k: round(statistics.median(f[phase][k] for f in frames), 3)
                    for k in frames[0][phase]
                }
        return out

    return {
        "renderer": trace["renderer"],
        "direct_text": trace["direct_text"]["mode"],
        "panes": trace["panes"],
        "zoom": trace["zoom"],
        "edges": trace["edges"],
        "rounds": trace["rounds"],
        "visible_graph_wire_pixels": wire_pixels,
        "all": for_direction(None),
        "push": for_direction("push"),
        "pull": for_direction("pull"),
    }


def run_edge_count(binary, folder, pane_count, edge_count, rounds, receipts=False, zoom=None, direct_text="off",
                   pulse=None):
    folder.mkdir(parents=True, exist_ok=False)
    env = checks.isolated_env(folder)
    with (folder / "config/graffitty/client.toml").open("a") as config:
        config.write('cursor_blink="off"\n[worlds.flat-3d.tab_switch]\neffect="push_pull"\n')

    with checks.PrivateServer(env, folder, "/bin/sh") as private:
        live = prepare_graph_workspace(private, pane_count, edge_count, receipts, tickers=not receipts)
        if pulse:
            env["GRAFFITTY_TEST_GRAPH_PULSE"] = "1"
            env["GRAFFITTY_TEST_GRAPH_PULSE_STATUS"] = pulse
        elif receipts:
            env["GRAFFITTY_TEST_RECEIPT_MARKERS"] = "1"
        else:
            env["GRAFFITTY_TEST_LIVE_PANES"] = ",".join(map(str, live))
        env.update(
            GRAFFITTY_TEST_GRAPH_TAB_PUSH="1",
            GRAFFITTY_TEST_GRID_DIR=str(folder),
            GRAFFITTY_TEST_PANES=str(pane_count),
            GRAFFITTY_TEST_EDGES=str(edge_count),
            GRAFFITTY_TEST_ROUNDS=str(rounds),
        )
        if zoom is not None:
            env["GRAFFITTY_TEST_GRAPH_ZOOM"] = repr(zoom)
        if direct_text != "off":
            env["GRAFFITTY_TEST_DIRECT_TEXT"] = direct_text
        with (folder / "app.log").open("w") as log:
            subprocess.run(
                [
                    str(binary),
                    "--workspace=Alpha",
                    "--plugin=flat-3d",
                    "--bench-workspace",
                    f"--session-connection={private.descriptor}",
                ],
                env=env,
                timeout=180,
                stdout=log,
                stderr=subprocess.STDOUT,
                check=True,
            )

    if pulse:
        return graph_pulse_pixels.check_pulse(folder, expected_status=pulse)
    if receipts:
        return check_receipts(folder, edge_count)
    trace = json.loads((folder / "trace.json").read_text())
    validate_direct_text(trace, direct_text)
    wire_pixels = validate_visible_graph(folder, pane_count, edge_count, trace)
    summary = summarize_trace(trace, wire_pixels)
    (folder / "summary.json").write_text(json.dumps(summary, indent=2))
    validate_live_transitions(trace)
    return summary


RECEIPT_FILL = (255, 194, 89)  # Received dot (1.0, 0.76, 0.35) at full alpha.


def receipt_orange(pixel):
    """Close to the received dot's fill; socket yellows sit at g >= 205, b >= 115."""
    return all(abs(a - b) <= limit for a, b, limit in zip(pixel[:3], RECEIPT_FILL, (6, 10, 14)))


def orange_near(image, at, scale, radius=4, minimum=12):
    """Whether a received dot's fill shows within `radius` points of window point `at`."""
    cx, cy = (round(v * scale) for v in at)
    reach = round(radius * scale)
    hits = sum(
        receipt_orange(image.getpixel((x, y)))
        for x in range(max(0, cx - reach), min(image.width, cx + reach + 1))
        for y in range(max(0, cy - reach), min(image.height, cy + reach + 1))
    )
    return hits >= minimum


def check_receipts(folder, expected):
    """Every received marker is painted orange, on the canvas and apart at each zoom."""
    shots = json.loads((folder / "receipts.json").read_text())["shots"]
    targets = [shot["target_zoom"] for shot in shots]
    assert len(targets) == len(RECEIPT_ZOOMS), shots
    assert all(math.isclose(a, b, rel_tol=1e-5) for a, b in zip(targets, RECEIPT_ZOOMS)), targets
    for shot in shots:
        name = shot["name"]
        assert math.isclose(shot["sheet_zoom"], shot["target_zoom"], rel_tol=0.01), (name, shot["sheet_zoom"])
        assert math.hypot(*shot["centroid_offset"]) <= 2, (name, shot["centroid_offset"], shot["moves"])
        marks = shot["markers"]
        assert len(marks) == expected and all(m["received"] for m in marks), (name, marks)
        left, top, right, bottom = shot["canvas"]
        with Image.open(folder / shot["image"]) as raw:
            image = raw.convert("RGB")
        for i, mark in enumerate(marks):
            x, y = mark["at"]
            assert left + 8 <= x <= right - 8 and top + 8 <= y <= bottom - 8, (name, mark, shot["canvas"])
            assert orange_near(image, mark["at"], shot["pixels_per_point"]), (name, mark)
            for other in marks[:i]:
                apart = math.dist(mark["at"], other["at"])
                assert apart >= 15.9, f"{mark['edge']} and {other['edge']} overlap at {name}: {apart}"
    print(json.dumps(shots, indent=2))
    return shots


def print_table(results):
    """Ready = first animated frame (clock started); moving = first frame past
    phase 0. `no_move` counts switches that never moved; their motion latency
    is left out of the moving columns, which print "none" when every switch is
    missing."""

    def pair(stats, width):
        if stats is None:
            return f"{'none':>{width}} {'none':>{width}}"
        return f"{stats['median']:>{width}.2f} {stats['p95']:>{width}.2f}"

    header = (
        f"{'edges':>5} {'text':>6} {'dir':>4} {'ready_p50':>9} {'ready_p95':>9} "
        f"{'moving_p50':>10} {'moving_p95':>10} {'no_move':>7} "
        f"{'cpu_p50':>8} {'cpu_p95':>8} {'ink_cap':>7} {'snaps':>7} {'over':>5} {'wire_px':>8}"
    )
    print(header)
    print("-" * len(header))
    for entry in results:
        for direction in ("push", "pull", "all"):
            row = entry[direction]
            ready = row["time_to_first_animated_frame_ms"]
            moving = row["time_to_first_moving_frame_ms"]
            cpu = row["cpu_ms"]
            px = entry["visible_graph_wire_pixels"]["settled"]
            missing = f"{row['switches_without_movement']}/{row['switches']}"
            print(
                f"{entry['edges']:>5} {entry['direct_text']:>6} {direction:>4} {pair(ready, 9)} {pair(moving, 10)} "
                f"{missing:>7} "
                f"{cpu['median']:>8.2f} {cpu['p95']:>8.2f} "
                f"{row['total_ink_captures']:>7} {row['total_snapshots']:>7} "
                f"{row['over_budget_frames']:>5} {px:>8}"
            )


def compare_direct_text(results):
    """Per edge count, each `--direct-text` mode's frame cost against the first mode run."""
    rows = []
    for edges in dict.fromkeys(r["edges"] for r in results):
        group = [r for r in results if r["edges"] == edges]
        base = group[0]["all"]
        for entry in group:
            row = entry["all"]
            ratio = {
                key: round(row[key]["median"] / base[key]["median"], 3) if base[key] and base[key]["median"] else None
                for key in ("cpu_ms", "draw_ms", "paint_ms")
            }
            rows.append({
                "edges": edges,
                "direct_text": entry["direct_text"],
                "against": group[0]["direct_text"],
                "cpu_ms": row["cpu_ms"],
                "draw_ms": row["draw_ms"],
                "paint_ms": row["paint_ms"],
                "median_ratio": ratio,
                "motion_paints_per_switch": row["motion_paints_per_switch"],
            })
    return rows


def print_comparison(rows):
    header = (
        f"{'edges':>5} {'text':>6} {'cpu_p50':>8} {'draw_p50':>8} {'paint_p50':>9} "
        f"{'cpu_x':>6} {'draw_x':>6} {'paint_x':>7} {'motion':>6}  vs"
    )
    print(header)
    print("-" * len(header))
    for row in rows:
        ratio = row["median_ratio"]
        motion = row["motion_paints_per_switch"]
        print(
            f"{row['edges']:>5} {row['direct_text']:>6} {row['cpu_ms']['median']:>8.2f} "
            f"{row['draw_ms']['median']:>8.2f} {row['paint_ms']['median']:>9.2f} "
            f"{ratio['cpu_ms'] or 0:>6.3f} {ratio['draw_ms'] or 0:>6.3f} {ratio['paint_ms'] or 0:>7.3f} "
            f"{motion['median'] if motion else 0:>6.0f}  {row['against']}"
        )


def self_test():
    """Offline checks of the A/B plumbing (no binaries, server or app)."""
    import tempfile
    import unittest

    def trace(mode, ok=True, failures=()):
        return {"direct_text": {"mode": mode, "ok": ok, "failures": list(failures)}}

    def summary(edges, mode, cpu):
        stats = {"median": cpu, "p95": cpu}
        motion = {"median": 9.0, "p95": 9.0} if mode == "motion" else {"median": 0.0, "p95": 0.0}
        return {"edges": edges, "direct_text": mode,
                "all": {"cpu_ms": stats, "draw_ms": stats, "paint_ms": stats, "motion_paints_per_switch": motion}}

    class DirectTextTests(unittest.TestCase):
        def test_modes_parse_in_order_once(self):
            self.assertEqual(parse_direct_text("off"), ["off"])
            self.assertEqual(parse_direct_text(" static, motion ,off"), ["static", "motion", "off"])
            for bad in ("", ",", "on", "motion,motion", "off,Motion"):
                with self.assertRaises(ValueError, msg=bad):
                    parse_direct_text(bad)

        def test_the_default_run_keeps_its_folder(self):
            root = Path(tempfile.gettempdir())
            self.assertEqual(run_folder(root, 10, "off", ["off"]), root / "edges-10")
            self.assertEqual(run_folder(root, 10, "off", ["off", "motion"]), root / "edges-10-off")
            self.assertEqual(run_folder(root, 300, "static", ["motion", "static"]), root / "edges-300-static")

        def test_the_trace_must_prove_the_requested_path(self):
            validate_direct_text(trace("motion"), "motion")
            with self.assertRaisesRegex(RuntimeError, "expected 'static'"):
                validate_direct_text(trace("motion"), "static")
            with self.assertRaisesRegex(RuntimeError, "expected 'off'"):
                validate_direct_text({}, "off")
            with self.assertRaisesRegex(RuntimeError, "switch 2: no direct terminal paint"):
                validate_direct_text(trace("static", False, ["switch 2: no direct terminal paint"]), "static")

        def test_comparison_is_against_the_first_mode_per_edge_count(self):
            rows = compare_direct_text([
                summary(10, "off", 2.0), summary(10, "motion", 3.0), summary(10, "static", 4.0),
                summary(100, "motion", 5.0), summary(100, "static", 2.5),
            ])
            self.assertEqual([(r["edges"], r["direct_text"], r["against"]) for r in rows], [
                (10, "off", "off"), (10, "motion", "off"), (10, "static", "off"),
                (100, "motion", "motion"), (100, "static", "motion"),
            ])
            self.assertEqual([r["median_ratio"]["cpu_ms"] for r in rows], [1.0, 1.5, 2.0, 1.0, 0.5])
            self.assertEqual(rows[1]["motion_paints_per_switch"]["median"], 9.0)

    suite = unittest.defaultTestLoader.loadTestsFromTestCase(DirectTextTests)
    result = unittest.TextTestRunner(verbosity=2).run(suite)
    raise SystemExit(0 if result.wasSuccessful() else 1)


def main():
    if "--self-test" in sys.argv[1:]:
        self_test()
    parser = argparse.ArgumentParser(
        description=__doc__,
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    parser.add_argument(
        "--gpui",
        type=Path,
        default=checks.ROOT / "target/release/graffitty-gpui",
        help="release graffitty-gpui built with --features terminal-bench",
    )
    parser.add_argument(
        "--server",
        type=Path,
        default=Path(os.environ.get("GRAFFITTY_TEST_SERVER", checks.ROOT / "target/release/gft")),
        help="release gft server binary",
    )
    parser.add_argument("--evidence", type=Path, required=True, help="new output directory")
    parser.add_argument(
        "--edges",
        default=",".join(map(str, DEFAULT_EDGES)),
        help="comma-separated edge counts to benchmark (default: 10,100,300)",
    )
    parser.add_argument("--panes", type=int, default=DEFAULT_PANES, help="panes on graph tab")
    parser.add_argument("--rounds", type=int, default=DEFAULT_ROUNDS, help="Push+Pull round trips")
    parser.add_argument(
        "--zoom",
        type=float,
        default=None,
        help="graph tab sheet zoom (default: grid fit, 1.8 / ceil(sqrt(panes)))",
    )
    parser.add_argument(
        "--receipt-markers",
        action="store_true",
        help="skip timing; capture four received markers at 4.6x and 0.45x",
    )
    parser.add_argument(
        "--graph-pulse",
        action="store_true",
        help="skip timing; capture one synthetic pulse at fixed ages and check its pixels",
    )
    parser.add_argument(
        "--direct-text",
        default="off",
        help="comma-separated terminal paths: off (macOS), motion and static "
        "(shipped Android direct path with / without motion glyph density)",
    )
    parser.add_argument("--self-test", action="store_true", help="run offline self-tests and exit")
    args = parser.parse_args()
    try:
        modes = parse_direct_text(args.direct_text)
    except ValueError as error:
        raise SystemExit(str(error)) from None
    if args.receipt_markers and modes != ["off"]:
        raise SystemExit("--receipt-markers runs only the macOS text path")
    if args.graph_pulse and (args.receipt_markers or modes != ["off"]):
        raise SystemExit("--graph-pulse runs alone on the macOS text path")

    edge_counts = [int(part.strip()) for part in args.edges.split(",") if part.strip()]
    if not edge_counts:
        raise SystemExit("At least one edge count is required")
    if args.zoom is not None and not (math.isfinite(args.zoom) and args.zoom > 0):
        raise SystemExit("--zoom must be a positive number")

    os.environ["GRAFFITTY_TEST_SERVER"] = str(args.server.resolve())
    evidence = args.evidence.resolve()
    evidence.mkdir(parents=True, exist_ok=False)

    layout_before = checks.live_layout_hash()
    results = []
    try:
        if args.receipt_markers:
            run_edge_count(args.gpui.resolve(), evidence / "receipts", 5, 4, 0, receipts=True)
            return
        if args.graph_pulse:
            # The receipt graph: five panes, four turn_completed wires, no tickers.
            for label, status in graph_pulse_pixels.STATUSES.items():
                run_edge_count(args.gpui.resolve(), evidence / f"pulse-{label}", 5, 4, 0,
                               receipts=True, pulse=status)
                print(f"{status} passed")
            return
        for edge_count in edge_counts:
            for mode in modes:
                results.append(
                    run_edge_count(
                        args.gpui.resolve(),
                        run_folder(evidence, edge_count, mode, modes),
                        args.panes,
                        edge_count,
                        args.rounds,
                        zoom=args.zoom,
                        direct_text=mode,
                    )
                )
    finally:
        if checks.live_layout_hash() != layout_before:
            raise RuntimeError(f"User layout file {checks.LIVE_LAYOUT} changed during benchmark")

    report = {
        "panes": args.panes,
        "zoom": args.zoom,
        "rounds": args.rounds,
        "edge_counts": edge_counts,
        "direct_text": modes,
        "results": results,
    }
    if len(modes) > 1:
        report["direct_text_comparison"] = compare_direct_text(results)
    (evidence / "results.json").write_text(json.dumps(report, indent=2))
    print_table(results)
    if len(modes) > 1:
        print()
        print_comparison(report["direct_text_comparison"])


if __name__ == "__main__":
    main()
