#!/usr/bin/env python3
"""Developer only: the pixels of one GPUI pane Expand, frame by frame (macOS).

Result: `<evidence>/expand-pixels.json` holds every frame's pixel deltas and
the checks. Exit 0: the take verified and the focused pane grew on screen.
Exit 1: a pixel check failed. Exit 2: the run cannot be judged (bad capture
or setup).

    cargo build --locked --release -p graffitty-cli
    cargo build --locked --release -p graffitty-gpui --bin graffitty-gpui --features terminal-bench
    uv run --no-project --with websocket-client --with pillow --with numpy python tests/gpui/expand_pixels.py \\
        --plugin flat-3d --evidence <new dir outside the checkout>

Re-measure a finished take: add `--verify-only`. Self-test without an app,
a server or a GPU: `python3 tests/gpui/expand_pixels.py --self-test`.

<details><summary>What runs</summary>

1. A new private server and XDG home in the evidence folder (as
   videos/gpui/recording/scripted.py). Its one `/bin/sh` pane is split into
   two tiled panes; tiling is turned on if the new tab had it off.
2. The panes are filled with magenta and cyan. The fill repaints on resize,
   so it stays solid after Expand changes the grid, and nothing else moves.
3. `graffitty-gpui --bench-workspace` runs the scripted capture with
   `GRAFFITTY_TEST_SCRIPTED_EXPAND=1`: 42 frames, no typed actions, and the
   bench expands the focused pane at frame 3.
4. The bench's `frames/scripted-capture.json` is checked like scripted.py's,
   plus the probe's top-level `expand` and each frame's `expand` object
   (scripted_capture.rs `expand_record`). Those are logged per frame.
5. Every frame is compared with the previous one and with frame 0. The
   magenta and cyan areas show which pane covers the screen.

</details>

<details><summary>Checks</summary>

- `capture`: 42 sequential same-size frames; the record matches the script,
  the clock and the viewport; its `pane` is one of the two split panes; every
  frame has exactly the `expand` fields, with `since_expand_ms` from frame 3.
- `setup` (exit 2 if missing): both colours show on frame 0.
- `still_before_expand`: frames 1-2 match frame 0.
- `no_blank_band`: the focused pane never loses colour coverage from its peak
  throughout the expansion (0.5 percentage points of frame tolerance).
  Repeat with `--alternate-screen` to compare a full-screen program.
- `no_early_dim`: the median colour of the covered pane must stay within
  five channel values of rest until the depth animation begins.
- `expanded`: the focused colour covers at least 10% more of the last frame
  than of frame 0.
- `settled`: the last two frames match and the last is not `animating`.

`--reverse collapse|interrupt` (Flat 2D only): 78 frames; the bench toggles
Expand again at frame 36 (after it lands) or 10 (mid-motion). Growth and the
peak check then cover frames before that toggle, and these checks are added:

- `echo_order`: the layout shows the focused pane expanded from a frame at or
  after 3 and before the toggle, then not expanded from the toggle on.
- `animation`: nothing moves before frame 3. Collapse: the expansion stops
  before the toggle, then the collapse runs. Interrupt: motion never stops
  from its start through the reversal. The last frame is at rest.
- `no_sheet_gap`: the focused colour covers its drawn sheet's interior within
  5 points of rest on every frame.
- `no_lower_band`: no row in the lower interior (50-90% of the sheet's
  height) is less than half covered.
- `returned`: the last frame matches frame 0, unexpanded, unraised, depth 0.

Use `sim_ms` for animation time. `real_ms` includes GPU readback and server latency.

"Match" means at most 0.5% of the pixels moved by more than 15 of 255.

</details>

Isolation and owner checks are scripted.py's. A world folder is read in
place; its captures may be private. Keep evidence local and outside the
checkout.
"""
import argparse
from itertools import accumulate
import json
import os
from pathlib import Path
import subprocess
import sys
import time
import unittest

ROOT = Path(__file__).resolve().parents[2]
for _path in (ROOT / "videos/gpui/recording", ROOT / "tests/gpui"):
    if str(_path) not in sys.path:
        sys.path.insert(0, str(_path))
import scripted  # noqa: E402

EXPAND_ENV = "GRAFFITTY_TEST_SCRIPTED_EXPAND"
FRAMES = 42
EXPAND_FRAME = 3
SCRIPT = {"frames": FRAMES, "actions": []}
WORLDS = ("flat-2d", "flat-3d")
MAGENTA, CYAN = (255, 0, 255), (0, 255, 255)
# A channel moving by more than this is a changed pixel...
DELTA = 15
# ...and a frame with at most this share of changed pixels matches.
STILL = 0.005
# Marker chroma counted as a pane's colour (world_flight_probe.SOLID).
SOLID = 60
# Each colour's least share of frame 0, and the focused colour's least growth.
MIN_AREA = 0.02
GROW = 1.10
BASE_FIELDS = {"index", "image", "sim_ms", "inputs"}
# scripted_capture.rs `expand_record`: each frame's `expand` object.
EXPAND_FIELDS = {"background_depth", "animating", "raised", "expanded", "rects", "drawn",
                 "real_ms", "since_expand_ms"}
# --reverse: the bench toggles Expand again at this frame, in a longer take (Flat 2D only).
REVERSE_TOGGLE = {"collapse": 36, "interrupt": 10}
REVERSE_FRAMES = 78
# The focused sheet's interior, inset by this share of its drawn size; its
# lower-interior rows run from 50% to 90% of its height.
INSET = 0.1
LOWER = (0.5, 0.9)
# Coverage inside the drawn sheet may drop this far below rest, and no
# lower-interior row may fall under BAND_ROW.
SHEET_LOSS = 0.05
BAND_ROW = 0.5
RESULT = "expand-pixels.json"
SETUP = "setup.json"
PANE_TIMEOUT = 10.0
FILL_SETTLE = 1.5


class Invalid(RuntimeError):
    """The take cannot be judged: rerun it."""


def script_for(reverse=None):
    """The bench script: no typing; 42 frames, or 78 with a second toggle."""
    return {"frames": REVERSE_FRAMES if reverse else FRAMES, "actions": []}


# --repaint-delay-ms: the longest wait between a resize repaint's cursor move and its fill.
MAX_REPAINT_DELAY_MS = 500


def repaint_delay(text):
    """--repaint-delay-ms: a plain decimal integer from 0 to 500."""
    if not (isinstance(text, str) and 1 <= len(text) <= 3 and text.isascii() and text.isdigit()) \
            or int(text) > MAX_REPAINT_DELAY_MS:
        raise argparse.ArgumentTypeError(f"--repaint-delay-ms must be an integer from 0 to {MAX_REPAINT_DELAY_MS}")
    return int(text)


def paint(rgb, alternate=False, delay_ms=0):
    """Shell text that fills its terminal with `rgb`, again on every resize, and then waits.

    With `delay_ms`, each resize repaint moves the cursor and sets the colour,
    waits that long, then fills: a program slow to redraw. The first paint is immediate."""
    if not all(isinstance(c, int) and not isinstance(c, bool) and 0 <= c <= 255 for c in rgb) or len(rgb) != 3:
        raise ValueError(f"Invalid colour {rgb!r}")
    if not isinstance(delay_ms, int) or isinstance(delay_ms, bool) or not 0 <= delay_ms <= MAX_REPAINT_DELAY_MS:
        raise ValueError(f"Invalid repaint delay {delay_ms!r}")
    r, g, b = rgb
    # Only validated integers reach the shell text.
    resize = f"'paint {delay_ms / 1000:.3f}'" if delay_ms else "paint"
    return (
        "set +m; stty -echo; " + ("tput smcup; " if alternate else "") + "tput civis; "
        f"paint() {{ printf '\\033[48;2;{r};{g};{b}m\\033[H'; "
        + ('if [ -n "$1" ]; then sleep "$1"; fi; ' if delay_ms else "")
        + "n=$(( $(tput lines) * $(tput cols) )); printf '%*s' \"$n\" ''; }; "
        f"trap {resize} WINCH; paint; while :; do sleep 60 & wait; done"
    )


def plugin_arg(text):
    """`flat-2d`, `flat-3d`, or an absolute world folder (world_flight_probe.world_folder)."""
    if text in WORLDS:
        return text
    from world_flight_probe import world_folder

    return str(world_folder(text))


# --- Capture -----------------------------------------------------------------


def _panes(checks, local):
    client = checks.PrivateClient(local, scripted.WORKSPACE, timeout=30)
    try:
        return client.topology
    finally:
        client.socket.close()


def split_tiled(checks, local):
    """Split the private shell into two tiled panes. Returns their ids in order."""
    topology = _panes(checks, local)
    if len(topology["panes"]) != 1:
        raise Invalid(f"Expected one empty shell, found {len(topology['panes'])} panes")
    client = checks.PrivateClient(local, scripted.WORKSPACE, timeout=30)
    try:
        reply = client.action("create", topology["panes"][0]["id"], kind="pane")
        if "created" not in reply:
            raise Invalid(f"Could not split the shell: {reply}")
    finally:
        client.socket.close()
    deadline = time.monotonic() + PANE_TIMEOUT
    while True:
        topology = _panes(checks, local)
        if len(topology["panes"]) == 2:
            break
        if time.monotonic() > deadline:
            raise Invalid(f"Expected two panes after the split, found {len(topology['panes'])}")
        time.sleep(.2)
    state = topology["workspace_state"]
    tabs = state["layout"]["tabs"]
    if len(tabs) != 1:
        raise Invalid(f"Expected one tab, found {sorted(tabs)}")
    (tab_id, tab), = tabs.items()
    if len(tab.get("windows", [])) != 2:
        raise Invalid(f"The tab holds {len(tab.get('windows', []))} windows, not 2")
    if not tab.get("enabled"):
        client = checks.PrivateClient(local, scripted.WORKSPACE, timeout=30)
        try:
            edit = dict(op="tab", tab=int(tab_id), layout=dict(tab, enabled=True), settings=None)
            reply = client.action("workspace_edit", expected_revision=state["revision"], edit=edit)
            if "error" in reply:
                raise Invalid(f"Could not tile the panes: {reply}")
        finally:
            client.socket.close()
        tab = _panes(checks, local)["workspace_state"]["layout"]["tabs"][tab_id]
        if not tab.get("enabled"):
            raise Invalid("The tab is still not tiled")
    return sorted(pane["id"] for pane in topology["panes"])


def fill_panes(checks, local, ids, alternate, delay_ms=0):
    """Magenta in the first pane, cyan in the second. Returns {id: rgb}."""
    colours = dict(zip(ids, (MAGENTA, CYAN)))
    client = checks.PrivateClient(local, scripted.WORKSPACE, timeout=30)
    try:
        for pid, rgb in colours.items():
            reply = client.action("rpc", pid, method="pane.send",
                                  params=dict(target=f"t{pid}", text=paint(rgb, alternate, delay_ms), enter=True))
            if "error" in reply:
                raise Invalid(f"pane.send failed for t{pid}: {reply}")
    finally:
        client.socket.close()
    time.sleep(FILL_SETTLE)
    return colours


def server_expanded(checks, local):
    """What the server's layout says is expanded once the bench quits (logged only)."""
    try:
        tabs = _panes(checks, local)["workspace_state"]["layout"]["tabs"]
        return {key: tab.get("expanded") for key, tab in tabs.items()}
    except Exception as error:  # Logged evidence only; never decides the result.
        return {"error": str(error)}


def capture(gpui: Path, evidence: Path, *, plugin: str | None = None, alternate=False, reverse=None,
            repaint_delay_ms=0) -> dict:
    """Run the Expand take into the new folder `evidence`. Returns its setup."""
    if reverse and plugin != "flat-2d":
        raise Invalid("--reverse runs on flat-2d only")
    script = scripted.parse_script(json.dumps(script_for(reverse)).encode())
    evidence.parent.mkdir(parents=True, exist_ok=True)
    scripted.new_private_folder(evidence)
    import screen_checks as checks

    script_path = evidence / "script.json"
    script_path.write_text(json.dumps(script, indent=2) + "\n", encoding="utf-8")
    frames = scripted.new_private_folder(evidence / scripted.FRAMES)
    run = evidence / "run"
    env = checks.isolated_env(run)
    with (run / "config/graffitty/client.toml").open("a") as config:
        config.write('cursor_blink="off"\n')
    before = checks.live_layout_hash()
    try:
        with checks.PrivateServer(env, run, "/bin/sh") as private:
            local = json.loads(private.descriptor.read_text())["local"]
            ids = split_tiled(checks, local)
            colours = fill_panes(checks, local, ids, alternate, repaint_delay_ms)
            env.update({scripted.SCRIPT_ENV: str(script_path.resolve()),
                        scripted.GRID_ENV: str(frames.resolve()), EXPAND_ENV: reverse or "1"})
            scripted.check_owner(private.descriptor, env, private.process.pid)
            command = [str(gpui), f"--workspace={scripted.WORKSPACE}", "--bench-workspace",
                       f"--session-connection={private.descriptor}"]
            if plugin:
                command.insert(2, f"--plugin={plugin}")
            log_path = evidence / "app.log"
            with log_path.open("w") as log:
                try:
                    subprocess.run(command, env=env, timeout=scripted.APP_TIMEOUT, stdout=log,
                                   stderr=subprocess.STDOUT, check=True)
                except subprocess.CalledProcessError as error:
                    raise Invalid(f"The bench failed ({error.returncode}); see {log_path}") from error
            expanded = server_expanded(checks, local)
    finally:
        if checks.live_layout_hash() != before:
            raise RuntimeError(f"The live layout {checks.LIVE_LAYOUT} changed during capture")
    setup = {"plugin": plugin, "alternate_screen": alternate, "panes": {str(pid): list(rgb) for pid, rgb in colours.items()},
             "expand_frame": EXPAND_FRAME, "reverse": reverse, "repaint_delay_ms": repaint_delay_ms,
             "server_expanded": expanded}
    (evidence / SETUP).write_text(json.dumps(setup, indent=2) + "\n")
    return setup


# --- Verification --------------------------------------------------------------


def _ms(value):
    return scripted._number(value) and value >= 0


def check_capture(record, panes, size, reverse=None):
    """scripted.check_completion on the base fields, then the Expand probe's own.

    Returns the capture summary and each frame's `expand` object."""
    if not isinstance(record, dict) or not isinstance(record.get("records"), list):
        raise Invalid("The completion record has no frame records")
    pane = record.get("pane")
    if isinstance(pane, bool) or pane not in panes:
        raise Invalid(f"The completion pane {pane!r} is not one of the split panes {sorted(panes)}")
    want = {"frame": EXPAND_FRAME, "pane": pane}
    if record.get("expand") != want:
        raise Invalid(f"Completion expand is {record.get('expand')!r}, expected {want!r}")
    base, expands = dict(record), []
    base["records"] = []
    for index, frame in enumerate(record["records"]):
        if not isinstance(frame, dict) or set(frame) != BASE_FIELDS | {"expand"}:
            raise Invalid(f"Record {index} is not a base record plus expand")
        expand = frame["expand"]
        if not isinstance(expand, dict) or set(expand) != EXPAND_FIELDS:
            raise Invalid(f"Record {index} expand has {sorted(expand) if isinstance(expand, dict) else expand!r}")
        since = expand["since_expand_ms"]
        if not _ms(expand["real_ms"]) or (since is None) != (index < EXPAND_FRAME) or not (since is None or _ms(since)):
            raise Invalid(f"Record {index} expand timing is {expand['real_ms']!r} / {since!r}")
        if expands and expand["real_ms"] < expands[-1]["real_ms"]:
            raise Invalid(f"Record {index} real_ms runs backwards")
        base["records"].append({key: frame[key] for key in BASE_FIELDS})
        expands.append(expand)
    script = scripted.parse_script(json.dumps(script_for(reverse)).encode())
    try:
        summary = scripted.check_completion(base, script, pane, size)
    except ValueError as error:
        raise Invalid(str(error)) from error
    return dict(summary, pane=pane), expands


def chroma(image, rgb):
    """world_flight_probe.chroma: ~255 on opaque marker paint, 0 elsewhere."""
    import numpy as np

    r, g, b = (image[..., i].astype(np.int16) for i in range(3))
    if rgb == MAGENTA:
        return np.where(np.abs(r - b) < 70, (r + b) // 2 - g, 0)
    return np.where(np.abs(g - b) < 70, (g + b) // 2 - r, 0)


def load(folder, name):
    import numpy as np
    from PIL import Image

    with Image.open(folder / name) as image:
        return np.asarray(image.convert("RGB")).astype(np.int16)


def changed(a, b):
    import numpy as np

    delta = np.abs(a - b).max(axis=2)
    return {"mean": round(float(delta.mean()), 3), "max": int(delta.max()),
            "changed": round(float((delta > DELTA).mean()), 5)}


def sheet_coverage(mask, rect, scale):
    """The focused colour's share of its drawn sheet's interior, and the
    lowest coverage of any lower-interior row. None when nothing is drawn."""
    height, width = mask.shape
    x, y, w, h = (value * scale for value in rect)
    left, right = max(0, round(x + w * INSET)), min(width, round(x + w * (1 - INSET)))
    top, bottom = max(0, round(y + h * INSET)), min(height, round(y + h * (1 - INSET)))
    low, high = max(0, round(y + h * LOWER[0])), min(height, round(y + h * LOWER[1]))
    if right <= left or bottom <= top or high <= low:
        return None, None
    rows = mask[low:high, left:right].mean(axis=1)
    return round(float(mask[top:bottom, left:right].mean()), 5), round(float(rows.min()), 5)


def reverse_checks(rows, key, reverse, scale):
    """Echo order, animation state, sheet coverage and the return for --reverse."""
    toggle = REVERSE_TOGGLE[reverse]
    states = [row["expanded"] for row in rows]
    echo = next((i for i, state in enumerate(states) if state == key), None)
    back = next((i for i in range(echo + 1, len(rows)) if states[i] != key), None) if echo is not None else None
    order = (echo is not None and back is not None and EXPAND_FRAME <= echo < toggle <= back
             and all(state is None for state in states[:echo]) and all(state is None for state in states[back:]))
    moving = [row["animating"] for row in rows]
    if not order:
        animation = False
    elif reverse == "collapse":
        # Expand lands before the toggle; collapse then runs and ends.
        animation = any(moving[echo:toggle]) and not moving[toggle - 1] and any(moving[back:])
    else:
        # The toggle reverses a motion that never stopped.
        first = next((i for i in range(echo, toggle) if moving[i]), None)
        animation = first is not None and all(moving[first:back + 1])
    animation = animation and not any(moving[:EXPAND_FRAME]) and not moving[-1]
    rest = rows[0]
    if rest["sheet"] is None or rest["sheet"] < 0.5 or rest["lower_row"] < 0.9:
        raise Invalid(f"The drawn rect of {key} does not match its colour at rest: "
                      f"{rest['sheet']} / {rest['lower_row']} at {scale}x")
    last = rows[-1]
    return {
        "echo_order": order,
        "animation": animation,
        "no_sheet_gap": all(row["sheet"] is not None and row["sheet"] >= rest["sheet"] - SHEET_LOSS for row in rows),
        "no_lower_band": all(row["lower_row"] is not None and row["lower_row"] >= BAND_ROW for row in rows),
        "returned": last["from_start"]["changed"] <= STILL and last["expanded"] is None
        and last["raised"] is None and last["background_depth"] == 0,
    }, {"echo_frame": echo, "back_frame": back}


def measure(evidence: Path) -> dict:
    """Pixel deltas and checks for a finished take. Raises Invalid when it cannot be judged."""
    import numpy as np

    setup = json.loads((evidence / SETUP).read_text())
    colours = {int(pid): tuple(rgb) for pid, rgb in setup["panes"].items()}
    reverse = setup.get("reverse")
    if reverse is not None and (reverse not in REVERSE_TOGGLE or setup.get("plugin") != "flat-2d"):
        raise Invalid(f"Reverse {reverse!r} on {setup.get('plugin')!r}: only collapse or interrupt on flat-2d")
    count = script_for(reverse)["frames"]
    folder = evidence / scripted.FRAMES
    try:
        size = scripted.check_frames(folder, count)
        record = json.loads((folder / scripted.COMPLETION).read_text())
    except (OSError, ValueError) as error:
        raise Invalid(str(error)) from error
    capture, expands = check_capture(record, colours, size, reverse)
    focused = capture["pane"]
    key = f"t{focused}"
    other = next(pid for pid in colours if pid != focused)
    start = previous = load(folder, scripted.frame_names(1)[0])
    background = chroma(start, colours[other]) > SOLID
    rows = []
    for index, (name, frame, expand) in enumerate(zip(scripted.frame_names(count), record["records"], expands)):
        pixels = start if index == 0 else load(folder, name)
        sheet = lower_row = None
        if reverse and isinstance(expand["drawn"], dict) and key in expand["drawn"]:
            sheet, lower_row = sheet_coverage(chroma(pixels, colours[focused]) > SOLID,
                                              expand["drawn"][key], capture["pixels_per_point"])
        # Sample the original footprint so a pane that disappears completely
        # cannot pass by leaving no coloured pixels to compare.
        early_shift = None
        if expand["background_depth"] == 0 and background.any():
            error = np.abs(pixels - start).max(axis=2)
            early_shift = float(np.median(error[background]))
        rows.append({
            "early_shift": early_shift,
            "index": index, "image": name, "sim_ms": frame["sim_ms"],
            "from_previous": changed(pixels, previous), "from_start": changed(pixels, start),
            "focused_area": round(float((chroma(pixels, colours[focused]) > SOLID).mean()), 5),
            "other_area": round(float((chroma(pixels, colours[other]) > SOLID).mean()), 5),
            "real_ms": expand["real_ms"], "since_expand_ms": expand["since_expand_ms"],
            "animating": expand["animating"], "raised": expand["raised"], "expanded": expand["expanded"],
            "background_depth": expand["background_depth"], "rects": expand["rects"], "drawn": expand["drawn"],
            **({"sheet": sheet, "lower_row": lower_row} if reverse else {}),
        })
        previous = pixels
    first, last = rows[0], rows[-1]
    if first["focused_area"] < MIN_AREA or first["other_area"] < MIN_AREA:
        raise Invalid(f"Frame 0 lacks a pane colour: focused {first['focused_area']:.2%}, "
                      f"other {first['other_area']:.2%}")
    moved = next((row["index"] for row in rows if row["from_start"]["changed"] > STILL), None)
    layout = next((row["index"] for row in rows if row["expanded"]), None)
    # Growth and the peak check cover the expansion only: up to the second toggle.
    grown = rows[:REVERSE_TOGGLE[reverse]] if reverse else rows
    checks = {
        "no_early_dim": layout is not None and rows[layout]["early_shift"] is not None
        and all(row["early_shift"] is None or row["early_shift"] <= 5 for row in rows),
        "still_before_expand": all(row["from_start"]["changed"] <= STILL for row in rows[1:EXPAND_FRAME]),
        # Only growth is expected. A resized grid can briefly lose several
        # rows before its shell repaints, even with the sheet still at rest.
        "no_blank_band": all(
            row["focused_area"] >= peak - STILL
            for row, peak in zip(grown, accumulate((r["focused_area"] for r in grown), max))
        ),
        "expanded": max(r["focused_area"] for r in grown) >= first["focused_area"] * GROW
        if reverse else last["focused_area"] >= first["focused_area"] * GROW,
        "settled": last["from_previous"]["changed"] <= STILL and not last["animating"],
    }
    frames_seen = {}
    if reverse:
        more, frames_seen = reverse_checks(rows, key, reverse, capture["pixels_per_point"])
        checks |= more
    return {"capture": capture, "focused": focused, "other": other, "first_changed_frame": moved,
            "reverse": reverse, **frames_seen,
            "first_expanded_frame": layout, "last_real_ms": last["real_ms"],
            "server_expanded": setup.get("server_expanded"), "checks": checks,
            "passed": all(checks.values()), "frames": rows}


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--evidence", type=Path, help="new private folder outside the checkout")
    parser.add_argument("--alternate-screen", action="store_true", help="paint in the alternate screen like a TUI")
    parser.add_argument("--repaint-delay-ms", type=repaint_delay, default=0,
                        help="wait between a resize repaint's cursor move and its fill (0-500, default 0)")
    parser.add_argument("--plugin", type=plugin_arg, help="flat-2d, flat-3d or an absolute world folder")
    parser.add_argument("--reverse", choices=sorted(REVERSE_TOGGLE),
                        help="toggle Expand back at frame 36 (collapse) or 10 (interrupt); flat-2d only")
    parser.add_argument("--gpui", type=Path, default=ROOT / "target/release/graffitty-gpui",
                        help="release graffitty-gpui built with --features terminal-bench")
    parser.add_argument("--server", type=Path, default=ROOT / "target/release/gft", help="release gft")
    parser.add_argument("--verify-only", action="store_true", help="re-measure an existing take")
    parser.add_argument("--self-test", action="store_true", help="run this file's tests and exit")
    args = parser.parse_args(argv)
    if args.self_test:
        program = unittest.main(module=__name__, argv=[sys.argv[0]], exit=False)
        return 0 if program.result.wasSuccessful() else 1
    if args.evidence is None:
        parser.error("--evidence is required")
    if args.reverse and not args.verify_only and args.plugin != "flat-2d":
        parser.error("--reverse needs --plugin flat-2d")
    evidence = args.evidence.resolve()
    if evidence.is_relative_to(ROOT):
        parser.error("Choose a private evidence folder outside the checkout")
    if not args.verify_only:
        if sys.platform != "darwin":
            parser.error("The Expand capture uses the macOS bench window")
        if evidence.exists():
            parser.error(f"{evidence} already exists; choose a new folder")
        os.environ["GRAFFITTY_TEST_SERVER"] = str(args.server.resolve(strict=True))
        try:
            capture(args.gpui.resolve(strict=True), evidence, plugin=args.plugin, alternate=args.alternate_screen,
                    reverse=args.reverse, repaint_delay_ms=args.repaint_delay_ms)
        except Invalid as error:
            print(f"Cannot judge: {error}", file=sys.stderr)
            return 2
    try:
        result = measure(evidence)
    except (Invalid, OSError, KeyError) as error:
        print(f"Cannot judge: {error}", file=sys.stderr)
        return 2
    (evidence / RESULT).write_text(json.dumps(result, indent=1) + "\n")
    for row in result["frames"]:
        print(f"{row['image']}  {row['real_ms']:8.1f} ms  prev {row['from_previous']['changed']:.4f}"
              f"  start {row['from_start']['changed']:.4f}  focused {row['focused_area']:.4f}"
              f"  other {row['other_area']:.4f}  animating {row['animating']}")
    print(json.dumps({"checks": result["checks"], "passed": result["passed"],
                      "first_changed_frame": result["first_changed_frame"],
                      "first_expanded_frame": result["first_expanded_frame"],
                      "last_real_ms": result["last_real_ms"], "result": str(evidence / RESULT)}))
    return 0 if result["passed"] else 1


# --- Self-test (no app, server or GPU) -------------------------------------------


def _have_pixels():
    try:
        import numpy  # noqa: F401
        from PIL import Image  # noqa: F401
    except ImportError:
        return False
    return True


def _expand(i, animating_until=20):
    rects = {"t1": [0, 0, 20, 20], "t2": [20, 0, 20, 20]}
    return {"background_depth": min(1., max(0, i - EXPAND_FRAME) / 10), "animating": EXPAND_FRAME <= i < animating_until,
            "raised": "t1" if i >= EXPAND_FRAME else None, "expanded": "t1" if i >= EXPAND_FRAME else None,
            "rects": rects, "drawn": rects, "real_ms": i * 25.,
            "since_expand_ms": (i - EXPAND_FRAME) * 25. if i >= EXPAND_FRAME else None}


def _record(pane=1, size=(40, 20), scale=1.0, animating_until=20):
    script = scripted.parse_script(json.dumps(SCRIPT).encode())
    return {
        "pane": pane, "workspace": scripted.WORKSPACE, "pixels_per_point": scale,
        "viewport": [size[0] / scale, size[1] / scale], "frames": FRAMES, "actions": 0,
        "clock": scripted.CLOCK, "renderer": "wgpu", "expand": {"frame": EXPAND_FRAME, "pane": pane},
        "records": [{"index": i, "image": name, "sim_ms": i * 1000 / 60, "inputs": 0,
                     "expand": _expand(i, animating_until)}
                    for i, name in enumerate(scripted.frame_names(script["frames"]))],
    }


class _FakeServer:
    def __init__(self, env, directory, shell):
        self.env, self.directory, self.shell = env, directory / "session-owner", shell
        self.process = type("P", (), {"pid": 4242})()

    def __enter__(self):
        self.directory.mkdir(parents=True)
        self.descriptor = self.directory / "server.json"
        self.descriptor.write_text(json.dumps({"pid": 4242, "local": {"url": "local", "token": "t"}}))
        (self.directory / "owner.json").write_text(json.dumps({"pid": 4242, "descriptor": str(self.descriptor)}))
        self.env["GRAFFITTY_SERVER_DESCRIPTOR"] = str(self.descriptor)
        _FakeServer.started = self
        return self

    def __exit__(self, *_):
        return False


class _FakeClient:
    """A private server's topology: one pane until split, tiling off until edited."""
    panes, enabled, sent, edits = [1], False, [], []

    def __init__(self, local, workspace, timeout):
        from unittest import mock

        self.socket = mock.Mock()
        windows = [{"key": f"w{p}"} for p in _FakeClient.panes]
        tab = {"enabled": _FakeClient.enabled, "windows": windows, "expanded": None}
        self.topology = {"panes": [{"id": p} for p in _FakeClient.panes],
                         "workspace_state": {"revision": 7, "layout": {"tabs": {"1": tab}}}}

    def action(self, action, session=-1, **params):
        if action == "create":
            _FakeClient.panes = _FakeClient.panes + [2]
            return {"created": 2}
        if action == "workspace_edit":
            _FakeClient.edits.append(params)
            _FakeClient.enabled = params["edit"]["layout"]["enabled"]
            return {"ok": True}
        _FakeClient.sent.append((session, params))
        return {"result": {}}


class LaunchTests(unittest.TestCase):
    def setUp(self):
        from unittest import mock
        import tempfile
        import types

        _FakeClient.panes, _FakeClient.enabled, _FakeClient.sent, _FakeClient.edits = [1], False, [], []

        def isolated_env(folder):
            (folder / "config/graffitty").mkdir(parents=True)
            (folder / "config/graffitty/client.toml").write_text("")
            return {"HOME": str(folder / "home"), "XDG_STATE_HOME": str(folder / "state")}

        fake = types.SimpleNamespace(isolated_env=isolated_env, PrivateServer=_FakeServer,
                                     PrivateClient=_FakeClient, live_layout_hash=lambda: "same",
                                     LIVE_LAYOUT=Path("layout"))
        self.enterContext(mock.patch.dict(sys.modules, {"screen_checks": fake}))
        self.enterContext(mock.patch.object(time, "sleep"))
        self.tmp = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        self.mock = mock

    def run_capture(self, returncode=0):
        seen = {}

        def app(command, env, timeout, **_):
            seen.update(command=command, env=env, timeout=timeout)
            folder = Path(env[scripted.GRID_ENV])
            (folder / scripted.COMPLETION).write_text(json.dumps(_record()))
            if returncode:
                raise subprocess.CalledProcessError(returncode, command)
        with self.mock.patch.object(subprocess, "run", side_effect=app):
            setup = capture(Path("/gpui"), self.tmp / "take", plugin="flat-3d")
        return setup, seen

    def test_two_tiled_panes_are_filled_and_the_bench_expands_without_typing(self):
        setup, seen = self.run_capture()
        self.assertEqual(setup["panes"], {"1": list(MAGENTA), "2": list(CYAN)})
        self.assertEqual(len(_FakeClient.edits), 1)
        self.assertTrue(_FakeClient.edits[0]["edit"]["layout"]["enabled"])
        self.assertEqual([(s, p["params"]["target"]) for s, p in _FakeClient.sent], [(1, "t1"), (2, "t2")])
        self.assertIn("trap paint WINCH", _FakeClient.sent[0][1]["params"]["text"])
        self.assertEqual(setup["repaint_delay_ms"], 0)
        env = seen["env"]
        self.assertEqual(env[EXPAND_ENV], "1")
        self.assertEqual(json.loads(Path(env[scripted.SCRIPT_ENV]).read_text()), {"frames": 42, "actions": []})
        self.assertEqual(seen["command"], ["/gpui", "--workspace=Scripted", "--plugin=flat-3d", "--bench-workspace",
                                           f"--session-connection={_FakeServer.started.descriptor}"])
        self.assertFalse(set(env) & set(scripted.OTHER_MODES))
        self.assertGreater(seen["timeout"], 900)
        self.assertEqual(json.loads((self.tmp / "take" / SETUP).read_text()), setup)

    def test_an_already_tiled_tab_is_left_alone(self):
        _FakeClient.enabled = True
        self.run_capture()
        self.assertEqual(_FakeClient.edits, [])

    def test_a_failed_bench_or_a_reused_folder_cannot_be_judged(self):
        with self.assertRaisesRegex(Invalid, "app.log"):
            self.run_capture(returncode=101)
        with self.mock.patch.object(subprocess, "run") as run, self.assertRaises(FileExistsError):
            capture(Path("/gpui"), self.tmp / "take")
        run.assert_not_called()

    def test_a_second_pane_before_the_split_stops_the_take(self):
        _FakeClient.panes = [1, 2]
        with self.mock.patch.object(subprocess, "run") as run, self.assertRaisesRegex(Invalid, "one empty shell"):
            capture(Path("/gpui"), self.tmp / "take")
        run.assert_not_called()

    def test_a_repaint_delay_reaches_both_fills_and_the_cli_refuses_bad_values(self):
        with self.mock.patch.object(subprocess, "run"):
            setup = capture(Path("/gpui"), self.tmp / "take", plugin="flat-2d", repaint_delay_ms=250)
        self.assertEqual(setup["repaint_delay_ms"], 250)
        self.assertEqual([p["params"]["text"] for _, p in _FakeClient.sent],
                         [paint(MAGENTA, delay_ms=250), paint(CYAN, delay_ms=250)])
        for bad in ("501", "-1", "2.5", "5;id"):
            with self.subTest(bad), self.assertRaises(SystemExit), self.mock.patch("sys.stderr"):
                main(["--repaint-delay-ms", bad, "--evidence", str(self.tmp / "cli")])
        self.assertFalse((self.tmp / "cli").exists())

    def test_reverse_sets_the_scenario_and_a_longer_script_on_flat_2d_only(self):
        seen = {}

        def app(command, env, timeout, **_):
            seen.update(env=env)
        with self.mock.patch.object(subprocess, "run", side_effect=app):
            setup = capture(Path("/gpui"), self.tmp / "take", plugin="flat-2d", reverse="interrupt")
        self.assertEqual(seen["env"][EXPAND_ENV], "interrupt")
        self.assertEqual(json.loads(Path(seen["env"][scripted.SCRIPT_ENV]).read_text()), {"frames": 78, "actions": []})
        self.assertEqual(setup["reverse"], "interrupt")
        with self.mock.patch.object(subprocess, "run") as run, self.assertRaisesRegex(Invalid, "flat-2d only"):
            capture(Path("/gpui"), self.tmp / "other", plugin="flat-3d", reverse="collapse")
        run.assert_not_called()
        for argv in (["--reverse", "collapse", "--plugin", "flat-3d"], ["--reverse", "back", "--plugin", "flat-2d"]):
            with self.subTest(argv=argv), self.assertRaises(SystemExit), \
                    self.mock.patch("sys.stderr"):
                main(argv + ["--evidence", str(self.tmp / "cli")])


class CaptureCheckTests(unittest.TestCase):
    def test_the_expand_fields_are_kept_and_every_field_is_strict(self):
        summary, expands = check_capture(_record(), {1: MAGENTA, 2: CYAN}, (40, 20))
        self.assertEqual(summary["pane"], 1)
        self.assertEqual([e["expanded"] for e in expands[:4]], [None, None, None, "t1"])

        def broken(change, at=5):
            record = _record()
            change(record, record["records"][at])
            return record

        cases = [
            (_record(pane=9), "split panes"), (_record(pane=True), "split panes"),
            (_record() | {"expand": {"frame": 4, "pane": 1}}, "Completion expand"),
            (_record() | {"expand": None}, "Completion expand"),
            (broken(lambda r, f: f.update(sim_ms=0)), "60 Hz"),
            (broken(lambda r, f: f.update(typed="x")), "base record plus expand"),
            (broken(lambda r, f: f.pop("expand")), "base record plus expand"),
            (broken(lambda r, f: f["expand"].pop("drawn")), "expand has"),
            (broken(lambda r, f: f["expand"].update(since_expand_ms=None)), "timing"),
            (broken(lambda r, f: f["expand"].update(since_expand_ms=1.), at=1), "timing"),
            (broken(lambda r, f: f["expand"].update(real_ms=-1.)), "timing"),
            (broken(lambda r, f: f["expand"].update(real_ms=1.)), "backwards"),
            (_record() | {"actions": 1}, "actions"),
            (_record() | {"records": []}, "every frame"),
        ]
        for record, error in cases:
            with self.subTest(error), self.assertRaisesRegex(Invalid, error):
                check_capture(record, {1: MAGENTA, 2: CYAN}, (40, 20))
        with self.assertRaisesRegex(Invalid, "window is"):
            check_capture(_record(), {1: MAGENTA, 2: CYAN}, (80, 20))

    def test_the_plugin_is_a_flat_world_or_an_absolute_world_folder(self):
        self.assertEqual(plugin_arg("flat-2d"), "flat-2d")
        self.assertEqual(plugin_arg("flat-3d"), "flat-3d")

    def test_the_fill_repaints_on_resize_and_never_reads_input(self):
        text = paint(CYAN)
        self.assertIn("48;2;0;255;255m", text)
        self.assertIn("trap paint WINCH", text)
        self.assertIn("stty -echo", text)
        self.assertNotIn("$!", text)  # Interactive sh may expand history.
        self.assertNotIn("smcup", text)
        self.assertIn("smcup", paint(CYAN, alternate=True))
        self.assertNotIn("sleep \"$1\"", text)

    def test_a_repaint_delay_waits_only_on_resize_and_only_takes_small_integers(self):
        text = paint(MAGENTA, delay_ms=120)
        # The cursor and colour come first, then the wait, then the fill.
        cursor, wait, fill = (text.index(part) for part in ("\\033[H'", 'sleep "$1"', "printf '%*s'"))
        self.assertLess(cursor, wait)
        self.assertLess(wait, fill)
        self.assertIn("trap 'paint 0.120' WINCH; paint; while", text)  # The first paint has no argument.
        self.assertIn("'paint 0.500'", paint(MAGENTA, delay_ms=500))
        self.assertIn("'paint 0.001'", paint(MAGENTA, delay_ms=1))
        self.assertEqual(paint(MAGENTA, delay_ms=0), paint(MAGENTA))
        for bad in (-1, 501, 1.5, True, "120", "1; rm -rf ~", None):
            with self.subTest(delay=bad), self.assertRaises(ValueError):
                paint(MAGENTA, delay_ms=bad)
        for bad in ((256, 0, 0), (1, 2), ("1", 2, 3), (True, 0, 0)):
            with self.subTest(colour=bad), self.assertRaises(ValueError):
                paint(bad)
        self.assertEqual([repaint_delay(t) for t in ("0", "7", "120", "500")], [0, 7, 120, 500])
        for bad in ("", "-1", "+5", " 5", "501", "1000", "1.5", "1e2", "0x10", "١٢", "5;id", "$(id)"):
            with self.subTest(text=bad), self.assertRaises(argparse.ArgumentTypeError):
                repaint_delay(bad)


def _reverse_take(mode, *, stays=False, moving_at=(), still_at=()):
    """Magenta's right edge `split` per frame: 4 px a frame toward 70 while
    expanded (echo at frame 4), back toward 40 after the toggle's echo."""
    toggle = REVERSE_TOGGLE[mode]
    splits, moving, states = [], [], []
    split = 40
    for index in range(REVERSE_FRAMES):
        state = "t1" if 4 <= index and (stays or index <= toggle) else None
        target = 70 if state else 40
        step = max(-4, min(4, target - split))
        split += step
        splits.append(split)
        moving.append((step != 0 or index in moving_at) and index not in still_at)
        states.append(state)
    records = []
    for index, name in enumerate(scripted.frame_names(REVERSE_FRAMES)):
        drawn = {"t1": [2, 2, splits[index] - 3, 36], "t2": [splits[index] + 1, 2, 77 - splits[index], 36]}
        depth = (splits[index - 1] - 40) / 30 if index else 0.
        records.append({"index": index, "image": name, "sim_ms": index * 1000 / 60, "inputs": 0, "expand": {
            "background_depth": depth, "animating": moving[index],
            "raised": 1 if states[index] or splits[index] > 40 else None, "expanded": states[index],
            "rects": drawn, "drawn": drawn, "real_ms": index * 25.,
            "since_expand_ms": (index - EXPAND_FRAME) * 25. if index >= EXPAND_FRAME else None}})
    record = {"pane": 1, "workspace": scripted.WORKSPACE, "pixels_per_point": 1.0, "viewport": [80., 40.],
              "frames": REVERSE_FRAMES, "actions": 0, "clock": scripted.CLOCK, "renderer": "wgpu",
              "expand": {"frame": EXPAND_FRAME, "pane": 1}, "records": records}
    return splits, record


@unittest.skipUnless(_have_pixels(), "needs numpy and pillow")
class ReverseMeasureTests(unittest.TestCase):
    """Synthetic Flat 2D takes for --reverse: magenta (t1, focused) expands and returns."""

    def take(self, mode, band_at=None, plugin="flat-2d", shift=0, **timeline):
        import numpy as np
        from PIL import Image
        import tempfile

        folder = Path(self.enterContext(tempfile.TemporaryDirectory()))
        (folder / scripted.FRAMES).mkdir()
        splits, record = _reverse_take(mode, **timeline)
        for index, name in enumerate(scripted.frame_names(REVERSE_FRAMES)):
            image = np.full((40, 80, 3), 30, dtype=np.uint8)
            image[2:38, 2:splits[index] - 1] = MAGENTA
            image[2:38, splits[index] + 1:78] = CYAN
            if index == band_at:
                image[28, 2:splits[index] - 1] = 30  # One blank row in the lower interior.
            Image.fromarray(image).save(folder / scripted.FRAMES / name)
        for frame in record["records"]:
            frame["expand"]["drawn"]["t1"][0] += shift
        (folder / scripted.FRAMES / scripted.COMPLETION).write_text(json.dumps(record))
        (folder / SETUP).write_text(json.dumps({"plugin": plugin, "reverse": mode,
                                                "panes": {"1": list(MAGENTA), "2": list(CYAN)}}))
        return folder

    def test_a_collapse_and_an_interrupt_that_return_pass(self):
        for mode, back in (("collapse", 37), ("interrupt", 11)):
            with self.subTest(mode):
                result = measure(self.take(mode))
                self.assertTrue(result["passed"], result["checks"])
                self.assertEqual((result["echo_frame"], result["back_frame"]), (4, back))
                self.assertLess(result["frames"][back + 3]["focused_area"], result["frames"][back - 1]["focused_area"])

    def test_one_blank_lower_row_fails_where_area_and_sheet_coverage_pass(self):
        checks = measure(self.take("collapse", band_at=40))["checks"]
        self.assertFalse(checks["no_lower_band"])
        self.assertTrue(checks["no_sheet_gap"] and checks["no_blank_band"] and checks["returned"])

    def test_a_missing_echo_a_stalled_interrupt_or_an_early_collapse_fails(self):
        stays = measure(self.take("collapse", stays=True))["checks"]
        self.assertFalse(stays["echo_order"] or stays["returned"])
        self.assertFalse(measure(self.take("interrupt", still_at=(8,)))["checks"]["animation"])
        self.assertFalse(measure(self.take("collapse", moving_at=(35,)))["checks"]["animation"])

    def test_a_drawn_rect_off_its_colour_or_a_3d_reverse_cannot_be_judged(self):
        with self.assertRaisesRegex(Invalid, "does not match its colour"):
            measure(self.take("collapse", shift=30))
        with self.assertRaisesRegex(Invalid, "only collapse or interrupt on flat-2d"):
            measure(self.take("collapse", plugin="flat-3d"))
        # A 42-frame record is not a reverse take.
        with self.assertRaisesRegex(Invalid, "frames is 42, expected 78"):
            check_capture(_record(), {1: MAGENTA, 2: CYAN}, (40, 20), reverse="interrupt")


@unittest.skipUnless(_have_pixels(), "needs numpy and pillow")
class MeasureTests(unittest.TestCase):
    """Synthetic takes: the focused (magenta, left) pane grows from frame 3."""

    def take(self, grow_at=EXPAND_FRAME, last_moves=False, early=None, animating_until=20):
        import numpy as np
        from PIL import Image
        import tempfile

        folder = Path(self.enterContext(tempfile.TemporaryDirectory()))
        (folder / scripted.FRAMES).mkdir()
        for index, name in enumerate(scripted.frame_names(FRAMES)):
            image = np.full((20, 40, 3), 30, dtype=np.uint8)
            split = 20 if index < grow_at else min(36, 20 + 4 * (index - grow_at + 1))
            image[2:18, 2:split - 1] = MAGENTA
            image[2:18, split + 1:38] = CYAN
            if last_moves and index == FRAMES - 1:
                image[0:2] = 250
            if early is not None and index == early:
                image[2:18, 2:10] = 200
            Image.fromarray(image).save(folder / scripted.FRAMES / name)
        (folder / scripted.FRAMES / scripted.COMPLETION).write_text(json.dumps(_record(animating_until=animating_until)))
        (folder / SETUP).write_text(json.dumps({"panes": {"1": list(MAGENTA), "2": list(CYAN)}}))
        return folder

    def test_an_expand_from_frame_3_that_settles_passes(self):
        result = measure(self.take())
        self.assertTrue(result["passed"], result["checks"])
        self.assertEqual((result["focused"], result["other"], result["first_changed_frame"]), (1, 2, EXPAND_FRAME))
        self.assertGreater(result["frames"][-1]["focused_area"], result["frames"][0]["focused_area"])
        self.assertLess(result["frames"][-1]["other_area"], result["frames"][0]["other_area"])
        self.assertEqual((result["frames"][3]["expanded"], result["first_expanded_frame"]), ("t1", EXPAND_FRAME))

    def test_no_growth_motion_before_expand_or_a_moving_end_fails(self):
        self.assertFalse(measure(self.take(grow_at=FRAMES))["checks"]["expanded"])
        self.assertFalse(measure(self.take(early=1))["checks"]["still_before_expand"])
        self.assertFalse(measure(self.take(last_moves=True))["checks"]["settled"])
        self.assertFalse(measure(self.take(animating_until=FRAMES))["checks"]["settled"])

    def test_early_dim_fails_before_the_layout_edge_moves(self):
        from PIL import Image
        folder = self.take()
        path = folder / scripted.FRAMES / scripted.frame_names(FRAMES)[EXPAND_FRAME]
        with Image.open(path) as image:
            frame = image.convert("RGB")
        frame.paste((0, 180, 180), (20, 2, 38, 18))
        frame.save(path)
        self.assertFalse(measure(folder)["checks"]["no_early_dim"])

    def test_a_one_frame_gap_fails_even_when_the_sheet_lands(self):
        from PIL import Image
        folder = self.take()
        path = folder / scripted.FRAMES / scripted.frame_names(FRAMES)[EXPAND_FRAME + 1]
        with Image.open(path) as image:
            frame = image.convert("RGB")
        frame.paste((30, 30, 30), (0, 8, 40, 20))
        frame.save(path)
        checks = measure(folder)["checks"]
        self.assertTrue(checks["expanded"] and checks["settled"])
        self.assertFalse(checks["no_blank_band"])

    def test_a_late_gap_can_still_cover_more_than_the_initial_tile(self):
        from PIL import Image

        folder = self.take()
        path = folder / scripted.FRAMES / scripted.frame_names(FRAMES)[EXPAND_FRAME + 6]
        with Image.open(path) as image:
            frame = image.convert("RGB")
        frame.paste((30, 30, 30), (2, 14, 35, 18))
        frame.save(path)
        result = measure(folder)
        rows = result["frames"]
        self.assertGreater(rows[EXPAND_FRAME + 6]["focused_area"], rows[0]["focused_area"])
        self.assertFalse(result["checks"]["no_blank_band"])

    def test_a_missing_colour_or_frame_cannot_be_judged(self):
        from PIL import Image

        folder = self.take()
        first = folder / scripted.FRAMES / scripted.frame_names(1)[0]
        with Image.open(first) as image:
            pixels = image.convert("RGB")
        pixels.paste((30, 30, 30), (20, 0, 40, 20))  # No cyan pane on frame 0.
        pixels.save(first)
        with self.assertRaisesRegex(Invalid, "lacks a pane colour"):
            measure(folder)
        folder = self.take()
        (folder / scripted.FRAMES / scripted.frame_names(FRAMES)[-1]).unlink()
        with self.assertRaisesRegex(Invalid, "Expected 42 frames"):
            measure(folder)


if __name__ == "__main__":
    raise SystemExit(main())
