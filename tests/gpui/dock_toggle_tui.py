"""Opt-in TUI fixture for tests/gpui/dock_toggle_probe.py (`--tui`,
`--tui-split`, `--tui-delay-ms`): a full-screen app that repaints on
SIGWINCH, judged through Cmd+B (rule 13). The normal probe never loads it.

Result first: each Main View toggle must show the app's content without a
gap, cover every tile to its edges as it moves (the old content held and
clipped while a tile shrinks, the repainted one while it grows), switch
once from the old repaint to the new one, end on the app's last repaint,
resize the PTY at most once, and never draw the content past the pane.
Frames showing the old content, frames drawn from held content, the bare
strip and how long a repaint takes to reach the screen are reported.

Fixture (`SCRIPT`, one per pane, in the alternate screen like a real TUI):
on start and on each SIGWINCH it reads `stty size`, clears, and draws in its
generation's colour (`GEN_COLOURS`, cycling): row 6 and the last row across
every column, a 2-column band down the middle column, a 2-column left rail
(rows 7 to the last but one) and a 2-column right rail on the last two
columns. The first pane also draws the probe's magenta block at its
top-left, so rules 1 to 12 still track it. Each repaint appends
`generation rows columns wall-seconds` to `tui-t<pane>.log`. Each repaint
reaches the PTY in one write, clear included. With `--tui-delay-ms` the app
writes the clear, waits, then draws, as a slow app does: the gap metric
must then fail (the fixture's self-check).
`--tui-split` adds a second pane to Beta's Main View before the app starts.
`--tui-silent` (split) runs a silent program in that second pane instead
(`SILENT`: primary screen, never writes after a resize): no slide may wait
HOLD_LIMIT for its repaint, and rule 13 judges the first pane only.

Rule 13, per pane and Main View phase (`PHASES`: rail-main-hide,
rail-main-show, main-hide, main-show), from the PNGs. Each image is located
by its row's `drawn` state, read right after its draw: the next row can be
later, after a render GPUI ran on its own between bench frames.

- gap: a frame without the left rail (the app cleared and had not drawn),
- flicker: the left rail's colour changes more than once,
- resize: more than one repaint logged between the phase's first and last
  rows (an intermediate size),
- final: the last frame shows another colour than the last repaint logged,
- spill: rail colour within SPILL_PX right of the pane's edge,
- bare: the full-width rows end (or the full-height columns stop) more
  than BARE_PX further from the tile's right (bottom) edge than at either
  rest (`bare`): the padding and cell remainder, never a strip the content
  left. This is the narrower new grid in a tile still wide (shrinking), or
  the old grid in a tile already grown (a stale first frame).
Reported: `stale_moving` (frames after the edge first moved that still
show the old repaint), `held` (frames drawn from the content kept as the
slide began, `held_panes`), `bare_px` (first moving frames, right and
bottom), `repaint_ms` (logged repaint to the first frame showing it).
"""
import json
import shlex
import time

import numpy as np
from PIL import Image

import screen_checks as checks

# The first four phases of terminal_bench/workspace/dock_toggle.rs: Main
# View hides and shows, sidebar as a rail and unfolded.
PHASES = 4
# Cycling repaint colours: unlike the pane, the docks, the green backdrop,
# the magenta and the cyan blocks.
GEN_COLOURS = ((255, 255, 0), (255, 128, 0), (0, 128, 255))
COLOUR_TOL = 40
# A rail fills at least this share of the rows (or columns) sampled.
RAIL_SHARE = .6
# Device px right of the pane's edge searched for spilled content.
SPILL_PX = 12
# Device px a rect may move and still count as at rest.
MOVED_PX = 2.
# Moving frames whose bare strip is reported.
STRIP_FRAMES = 3
# A band row (or column) of content spans at least this share of the pane.
BAND_SHARE = .5
# Device px a frame may leave bare beyond the larger of its two rests'.
BARE_PX = 2.
# Logical px the gap between two side-by-side split tiles may drift (Godot GAP_PX).
SPLIT_GAP_PX = 4.

SCRIPT = r"""log=$1 marker=$2 delay=$3 gen=0 frame=$1.frame
paint() {
  set -- $(stty size)
  r=$1 c=$2 gen=$((gen + 1))
  case $((gen % 3)) in 1) k='255;255;0';; 2) k='255;128;0';; *) k='0;128;255';; esac
  # Built with builtins, written in one piece as a well-behaved TUI does;
  # a delay writes the clear first, as a slow one does.
  {
    [ "$delay" = 0 ] && printf '\033[H\033[2J'
    if [ "$marker" = 1 ]; then
      i=1; while [ $i -le 5 ]; do printf '\033[%d;1H\033[48;2;255;0;255m          \033[0m' $i; i=$((i + 1)); done
    fi
    printf '\033[6;1H\033[48;2;%sm%*s\033[0m' "$k" $c ''
    i=1; while [ $i -le $r ]; do printf '\033[%d;%dH\033[48;2;%sm  \033[0m' $i $((c / 2)) "$k"; i=$((i + 1)); done
    i=7; while [ $i -lt $r ]; do printf '\033[%d;1H\033[48;2;%sm  \033[0m' $i "$k"; i=$((i + 1)); done
    i=1; while [ $i -lt $r ]; do printf '\033[%d;%dH\033[48;2;%sm  \033[0m' $i $((c - 1)) "$k"; i=$((i + 1)); done
    printf '\033[%d;1H\033[48;2;%sm%*s\033[0m' $r "$k" $c ''
  } > "$frame"
  if [ "$delay" != 0 ]; then printf '\033[H\033[2J'; sleep "$delay"; fi
  cat "$frame"
  printf '%s %s %s %s\n' "$gen" "$r" "$c" "$(perl -MTime::HiRes=time -e 'printf "%.4f", time')" >> "$log"
}
printf '\033[?1049h\033[?25l'
trap paint WINCH
paint
while :; do sleep 60 & wait $!; done
"""


# `--tui-silent`'s second pane: a line on the primary screen, then a
# program that never writes again (as `sleep`, `cat` or a quiet log).
SILENT = "printf 'silent pane, primary screen: the terminal reflows it\\n'; exec cat"


def prepare(local, folder, split, delay_ms, silent=False):
    """Starts the fixture in Beta's pane (and a second one with `split`,
    silent with `silent`). Returns the pane ids, the marker pane first."""
    client = checks.PrivateClient(local, "Beta", timeout=30)
    try:
        panes = client.topology["panes"]
        if len(panes) != 1:
            raise RuntimeError(f"Expected 1 Beta pane, got {len(panes)}")
        if split:
            reply = client.action("create", panes[0]["id"], kind="pane")
            if "created" not in reply:
                raise RuntimeError(f"Failed to split Beta: {reply}")
    finally:
        client.socket.close()
    if split:
        time.sleep(.8)
    client = checks.PrivateClient(local, "Beta", timeout=30)
    try:
        ids = sorted(p["id"] for p in client.topology["panes"])
        if len(ids) != (2 if split else 1):
            raise RuntimeError(f"Expected {2 if split else 1} Beta panes, got {ids}")
        script = folder / "tui.sh"
        script.write_text(SCRIPT)
        delay = f"{delay_ms / 1000:.3f}" if delay_ms else "0"
        for index, pid in enumerate(ids):
            words = ["sh", str(script), str(folder / f"tui-t{pid}.log"), "1" if index == 0 else "0", delay]
            text = SILENT if silent and index else " ".join(map(shlex.quote, words))
            reply = client.action("rpc", pid, method="pane.send",
                                  params=dict(target=f"t{pid}", text=text, enter=True))
            if "error" in reply:
                raise RuntimeError(f"pane.send failed for t{pid}: {reply}")
    finally:
        client.socket.close()
    time.sleep(1.)
    return ids


def read_log(path):
    """[(generation, rows, columns, wall)] from a pane's repaint log."""
    if not path.exists():
        return []
    entries = []
    for line in path.read_text().splitlines():
        parts = line.split()
        if len(parts) == 4:
            entries.append((int(parts[0]), int(parts[1]), int(parts[2]), float(parts[3])))
    return entries


def colour_of(generation):
    return (generation - 1) % len(GEN_COLOURS)


def masks(pixels):
    return [np.abs(pixels - np.array(colour)).max(axis=2) <= COLOUR_TOL for colour in GEN_COLOURS]


def left_rail(found, rect):
    """The colour index of the left rail inside `rect`, or None."""
    x, y, w, h = rect
    rows = slice(int(y + h * .35), int(y + h * .75))
    columns = slice(max(int(x), 0), int(x + w * .25))
    shares = [m[rows, columns].mean(axis=0).max(initial=0.) for m in found]
    best = int(np.argmax(shares))
    return best if shares[best] >= RAIL_SHARE else None


def right_rail(found, rect, width):
    """(colour, end x) of the rightmost rail column from the pane's middle
    to SPILL_PX past its edge, or None."""
    x, y, w, h = rect
    rows = slice(int(y + h * .35), int(y + h * .75))
    x0, x1 = int(x + w * .5), min(int(x + w) + SPILL_PX, width)
    best = None
    for k, m in enumerate(found):
        columns = np.flatnonzero(m[rows, x0:x1].mean(axis=0) >= RAIL_SHARE)
        if len(columns) and (best is None or x0 + columns[-1] + 1 > best[1]):
            best = (k, x0 + int(columns[-1]) + 1)
    return best


def bare(found, rect):
    """(right, bottom): device px of `rect` past the content's full-width
    rows and full-height columns (the bands, rails and last row), each None
    when no band shows. Negative: the content reaches past the edge."""
    x, y, w, h = rect
    shown = found[0] | found[1] | found[2]
    x0, y0 = max(int(x), 0), max(int(y), 0)
    region = shown[y0:min(int(y + h) + SPILL_PX, shown.shape[0]), x0:min(int(x + w) + SPILL_PX, shown.shape[1])]
    if not region.size:
        return None, None
    rows = np.flatnonzero(region.mean(axis=1) >= BAND_SHARE * min(1., w / region.shape[1]))
    columns = np.flatnonzero(region.mean(axis=0) >= BAND_SHARE * min(1., h / region.shape[0]))
    right = max((np.flatnonzero(region[r]).max() + 1 for r in rows), default=None)
    bottom = max((np.flatnonzero(region[:, c]).max() + 1 for c in columns), default=None)
    return (None if right is None else round(float(x + w - (x0 + right)), 1),
            None if bottom is None else round(float(y + h - (y0 + bottom)), 1))


def judge(folder, record, launch):
    """Rule 13. Returns (problem or None, summary); a problem starting with
    "invalid:" means the run cannot be judged."""
    phases = [meta["name"] for meta in record["phases"]]
    frames = {name: [f for f in record["frames"] if f["phase"] == name] for name in phases}
    if any(not rows or any("drawn" not in row for row in rows) for rows in frames.values()):
        return "invalid: rule 13 needs each row's `drawn` state (rebuild the bench)", {}
    all_keys = sorted(frames[phases[0]][0]["drawn"]["panes"])
    if len(all_keys) != len(launch["tui"]["panes"]):
        return f"invalid: the bench shows panes {all_keys}, the fixture ran in {launch['tui']['panes']}", {}
    silent = launch["tui"].get("silent_panes", [])
    log = (folder / "app.log").read_text(errors="replace") if (folder / "app.log").exists() else ""
    # A pane that never repaints (primary screen) must never hold a slide
    # (`dock_slide::HeldPanes::ready`): the terminal's reflow is its content.
    if silent and "no repaint from a resized terminal" in log:
        return dict(frame=0, phase=phases[0], reason=f"a slide waited HOLD_LIMIT for a repaint with silent "
                                                     f"{silent} in Main View"), {}
    keys = [key for key in all_keys if key not in silent]
    logs = {key: read_log(folder / f"tui-{key}.log") for key in keys}
    # A live world (3D, glass) never holds the slide (`dock_slide::slide_hold`):
    # a growing grid moves before its program repaints, and its pane keeps the
    # content it showed (`HeldPanes`), its far side bare until the repaint.
    world_holds = any(row.get("holding") for row in record["frames"])
    summary, problem = {}, None
    rest_grids = []
    rest_grid_comparisons = 0
    for index, name in enumerate(phases):
        rows = frames[name]
        images = []
        for row in rows:
            with Image.open(folder / row["image"]) as shot:
                images.append(masks(np.asarray(shot.convert("RGB")).astype(np.int16)))
        with Image.open(folder / rows[0]["image"]) as shot:
            width = shot.width
        drawn = [row["drawn"] for row in rows]
        all_hints = {}
        for k in all_keys:
            pane_hints = []
            for row, shown in zip(rows, drawn):
                frozen = pane_hints and row.get("holding") and row.get("freeze") is True
                pane_hints.append(pane_hints[-1] if frozen else shown["panes"].get(k))
            if any(h is None for h in pane_hints):
                return f"invalid: {name}: {k} missing from a row", summary
            all_hints[k] = pane_hints
        # Deterministic rest PTY grids across phases for matching tile layouts (within MOVED_PX).
        for frame_index in (0, len(rows) - 1):
            row = rows[frame_index]
            grids = row.get("grids")
            if isinstance(grids, dict) and all(k in grids for k in all_keys):
                device = float(row.get("device") or 1.0)
                rects = {k: [float(v) for v in all_hints[k][frame_index]] for k in all_keys}
                snapshot = {k: list(grids[k]) for k in all_keys}
                match = next(
                    (
                        entry for entry in rest_grids
                        if abs(entry[0] - device) < 1e-2
                        and all(
                            abs(a - b) <= MOVED_PX
                            for k in all_keys
                            for a, b in zip(rects[k], entry[1][k])
                        )
                    ),
                    None,
                )
                if match is None:
                    rest_grids.append((device, rects, name, frame_index, snapshot))
                else:
                    rest_grid_comparisons += 1
                    _, _, prev_name, prev_frame, prev_snapshot = match
                    if snapshot != prev_snapshot and problem is None:
                        problem = dict(
                            frame=frame_index,
                            phase=name,
                            reason=f"same rest tiles had different PTY grids: {snapshot} vs "
                                   f"{prev_name} frame {prev_frame} {prev_snapshot}",
                        )
        # 2-tile side-by-side split gap invariance (Godot dock_slide_edges_smoke GAP_PX).
        split_gap_drift = None
        if len(all_keys) == 2:
            a_key, b_key = all_keys
            gaps, missing_overlap = [], None
            for i in range(len(rows)):
                a, b = sorted((all_hints[a_key][i], all_hints[b_key][i]), key=lambda r: r[0])
                if a[1] < b[1] + b[3] and b[1] < a[1] + a[3]:
                    gaps.append((i, b[0] - (a[0] + a[2])))
                elif missing_overlap is None:
                    missing_overlap = i
            if gaps and gaps[0][0] == 0:
                rest_gap = gaps[0][1]
                worst = max(gaps, key=lambda pair: abs(pair[1] - rest_gap))
                split_gap_drift = round(float(worst[1] - rest_gap), 1)
                if missing_overlap is not None:
                    if problem is None:
                        problem = dict(
                            frame=missing_overlap,
                            phase=name,
                            reason=f"split tiles lost vertical overlap on frame {missing_overlap}",
                        )
                else:
                    device = float(rows[worst[0]].get("device") or 1.0)
                    limit = SPLIT_GAP_PX * device
                    if abs(worst[1] - rest_gap) > limit and problem is None:
                        problem = dict(
                            frame=worst[0],
                            phase=name,
                            reason=f"split tile gap drifted {worst[1] - rest_gap:+.1f} px (limit {limit:.1f} px)",
                        )
        for key in keys:
            hints = all_hints[key]
            gens = [left_rail(found, rect) for found, rect in zip(images, hints)]
            rights = [right_rail(found, rect, width) for found, rect in zip(images, hints)]
            # The phase's own frames: the next phase's setup (tui1: unfolding
            # the sidebar before main-hide, 93 columns) is not this toggle.
            repaints = [e for e in logs[key] if drawn[0]["wall"] <= e[3] <= drawn[-1]["wall"]]
            rest = hints[0]
            moving = [i for i, rect in enumerate(hints) if i and max(abs(rect[0] - rest[0]),
                      abs(rect[0] + rect[2] - rest[0] - rest[2]), abs(rect[1] + rect[3] - rest[1] - rest[3])) > MOVED_PX]
            first_moving = moving[0] if moving else None
            old, new = gens[0], gens[-1]
            stale = [i for i in moving if old is not None and old != new and gens[i] == old]
            bares = [bare(found, rect) for found, rect in zip(images, hints)]
            strips = [(i, *bares[i]) for i in moving[:STRIP_FRAMES]]
            # What the content leaves bare at rest, before and after: the
            # padding and the cell remainder. A moving frame never leaves more.
            allowed = [max((b[axis] for b in (bares[0], bares[-1]) if b[axis] is not None), default=None)
                       for axis in (0, 1)]
            over = [(i, axis, b[axis]) for i, b in enumerate(bares) for axis in (0, 1)
                    if allowed[axis] is not None and b[axis] is not None and b[axis] > allowed[axis] + BARE_PX]
            held_bare = [o for o in over if not world_holds and key in drawn[o[0]]["held_panes"]]
            uncovered = [o for o in over if o not in held_bare]
            spills = [i for i, (rect, rail) in enumerate(zip(hints, rights))
                      if rail is not None and rail[1] > rect[0] + rect[2] + 2]
            latency = None
            if repaints:
                last = repaints[-1]
                shown = next((i for i, g in enumerate(gens) if g == colour_of(last[0]) and drawn[i]["wall"] >= last[3]), None)
                if shown is not None:
                    latency = round((drawn[shown]["wall"] - last[3]) * 1000., 1)
            switches = sum(1 for a, b in zip(gens, gens[1:]) if a is not None and b is not None and a != b)
            metrics = dict(gens=gens, repaints=[e[:3] for e in repaints], first_moving=first_moving,
                           stale_moving=len(stale), bare_px=strips, bare_rest_px=allowed, repaint_ms=latency,
                           spill_frames=spills, held=[i for i, shown in enumerate(drawn) if key in shown["held_panes"]],
                           held_bare=held_bare)
            if split_gap_drift is not None:
                metrics["split_gap_drift_px"] = split_gap_drift
            summary[f"{name}:{key}"] = metrics
            issue = None
            if old is None:
                return f"invalid: {name}: {key} shows no left rail at rest", summary
            elif None in gens:
                issue = dict(frame=gens.index(None), reason=f"{key}: repaint gap (no content on screen)")
            elif switches > 1:
                issue = dict(frame=next(i for i in range(1, len(gens)) if gens[i] != gens[i - 1]),
                             reason=f"{key}: content switched {switches} times")
            elif len(repaints) > 1:
                issue = dict(frame=0, reason=f"{key}: {len(repaints)} PTY sizes in one toggle: "
                                             f"{[e[1:3] for e in repaints]}")
            elif repaints and new != colour_of(repaints[-1][0]):
                issue = dict(frame=len(gens) - 1, reason=f"{key}: the last repaint (generation {repaints[-1][0]}) "
                                                         f"never showed")
            elif spills:
                issue = dict(frame=spills[0], reason=f"{key}: content drawn past the pane's edge")
            elif uncovered:
                i, axis, px = uncovered[0]
                issue = dict(frame=i, reason=f"{key}: content leaves {px:.0f} px of the tile bare at its "
                                             f"{('right', 'bottom')[axis]} (rest {allowed[axis]:.0f} px)")
            if issue and problem is None:
                problem = issue if isinstance(issue, str) else dict(issue, phase=name)
    if rest_grids:
        summary["rest_grid_comparisons"] = rest_grid_comparisons
    return problem, summary


def check_rule13():
    """Rule 13 on synthetic frames of a growing tile: a clean toggle passes;
    a cleared frame (gap), a flicker back to the old repaint, two PTY sizes,
    a last repaint that never shows, content past the pane's edge and the
    old, narrower content in the grown tile (bare) fail; a frame showing the
    freeze is judged where its capture frame drew the panes, and in a world
    that never holds, a pane showing its held content may leave it bare.

        uv run --with 'Pillow>=12,<13' --with 'numpy>=2' --with websocket-client \\
          python -c 'import sys; sys.path.insert(0, "tests/gpui"); import dock_toggle_tui as t; t.check_rule13()'
    """
    import tempfile
    from pathlib import Path
    pane = (41, 43, 49)
    rights = [700, 700, 720, 740, 760, 780, 780]
    # Each repaint's content ends where its size's tile does.
    ends = (700, 780)
    walls = [10. + i * .03 for i in range(len(rights))]

    def case(gens, logged, spill=False, frozen=None, held=()):
        folder = Path(tempfile.mkdtemp())
        rows = []
        for i, (right, gen) in enumerate(zip(rights, gens)):
            if i == frozen:
                # The hold shows the capture frame's pixels; the bench reads
                # the new layout's rect for it, which shows nothing there.
                right = rights[i - 1]
            pixels = np.zeros((500, 800, 3), np.uint8)
            pixels[:] = (0, 255, 0)
            pixels[40:460, 20:right] = pane
            if gen is not None:
                colour, end = GEN_COLOURS[gen], ends[min(gen, 1)]
                shown = min(end, right)
                pixels[60:68, 26:shown] = colour       # row 6, full width
                pixels[440:448, 26:shown] = colour     # the last row
                pixels[40:448, 300:308] = colour       # the middle column
                pixels[120:440, 26:34] = colour        # the left rail
                if end <= right:
                    pixels[40:440, end - 8:end] = colour   # the right rail
                if spill and i == 3:
                    pixels[40:450, right:right + 8] = colour
            image = f"main-show-{i:03d}.png"
            Image.fromarray(pixels).save(folder / image)
            # Rows are read before their draw (what image i - 1 drew, or a
            # render after it); `drawn` is read right after image i's.
            before = rights[max(i - 1, 0)]
            rect = [120., 40., 600., 380.] if i == frozen else [20., 40., float(right - 20), 420.]
            rows.append(dict(phase="main-show", frame=i, image=image, wall=walls[i],
                             panes={"t1": [20., 40., float(before - 20), 420.]},
                             holding=i == frozen, freeze=True if i == frozen else None,
                             drawn=dict(panes={"t1": rect}, held_panes=["t1"] if i in held else [],
                                        wall=walls[i] + .01)))
        (folder / "tui-t1.log").write_text("".join(f"{g} 30 80 {w}\n" for g, w in logged))
        record = dict(phases=[dict(name="main-show")], frames=rows)
        return judge(folder, record, dict(tui=dict(panes=["t1"])))

    clean = [0, 0, 1, 1, 1, 1, 1]
    cases = [
        ("clean", clean, [(2, walls[1] + .005)], None),
        ("gap", [0, 0, None, 1, 1, 1, 1], [(2, walls[1] + .005)], "repaint gap"),
        ("flicker", [0, 0, 1, 0, 1, 1, 1], [(2, walls[1] + .005)], "switched"),
        ("two sizes", clean, [(2, walls[1] + .005), (3, walls[2] + .005)], "PTY sizes"),
        ("never shows", [0] * 7, [(2, walls[1] + .005)], "never showed"),
        ("spill", clean, [(2, walls[1] + .005)], "past the pane"),
        ("bare", [0, 0, 0, 1, 1, 1, 1], [(2, walls[1] + .005)], "bare at its right"),
        ("frozen", [0, 0, 0, 1, 1, 1, 1], [(2, walls[1] + .005)], None),
        # A live world never holds: the grown tile keeps the held content.
        ("live held", [0, 0, 0, 1, 1, 1, 1], [(2, walls[1] + .005)], None),
    ]
    for name, gens, logged, expected in cases:
        problem, summary = case(gens, logged, spill=name == "spill", frozen=2 if name == "frozen" else None,
                                held=(2,) if name == "live held" else ())
        reason = problem and (problem if isinstance(problem, str) else problem["reason"])
        assert (expected is None and problem is None) or (expected and reason and expected in reason), \
            f"{name}: {problem} {summary}"

    # Split-tile gap invariance and deterministic rest PTY grids across phases.
    def split_case(gap_drift=0., mismatch_rest_grid=False, rest_jitter=0., separate=False, blank_rest=False):
        folder = Path(tempfile.mkdtemp())
        all_rows = []
        for phase_idx, phase_name in enumerate(("main-hide", "main-show")):
            for i, right in enumerate(rights):
                mid = 20 + (right - 20) // 2
                drift = gap_drift if (phase_idx == 0 and i == 3) else 0.
                jitter = rest_jitter if (phase_idx == 1 and i == 0) else 0.
                if separate and phase_idx == 0 and i == 3:
                    t1 = [20., 40., float(mid - 24), 200.]
                    t2 = [float(mid + 4), 260., float(right - (mid + 4)), 200.]
                else:
                    t1 = [20. + jitter, 40., float(mid - 24), 420.]
                    t2 = [float(mid + 4) + drift + jitter, 40., float(right - (mid + 4)), 420.]
                pixels = np.zeros((500, 800, 3), np.uint8)
                pixels[:] = (0, 255, 0)
                for pane_idx, rect in enumerate((t1, t2)):
                    x0, y0, rw, rh = map(int, rect)
                    pixels[y0:y0 + rh, x0:x0 + rw] = pane
                    if blank_rest and phase_idx == 0 and i == 0 and pane_idx == 0:
                        continue
                    colour = GEN_COLOURS[0 if i < 2 else 1]
                    pixels[y0 + 20:y0 + 28, x0 + 4:x0 + rw] = colour
                    pixels[y0 + rh - 20:y0 + rh - 12, x0 + 4:x0 + rw] = colour
                    pixels[y0:y0 + rh - 12, x0 + rw // 2:x0 + rw // 2 + 8] = colour
                    pixels[y0 + int(rh * .2):y0 + rh - 20, x0 + 4:x0 + 12] = colour
                    pixels[y0:y0 + rh - 20, x0 + rw - 8:x0 + rw] = colour
                image = f"{phase_name}-{i:03d}.png"
                Image.fromarray(pixels).save(folder / image)
                base_wall = walls[i] + phase_idx * 10.
                grid = [40, 30] if i < 2 else [44, 30]
                if mismatch_rest_grid and phase_idx == 1 and i == 0:
                    grid = [38, 30]
                all_rows.append(dict(
                    phase=phase_name, frame=i, image=image, wall=base_wall, device=1.0,
                    grids={"t1": grid, "t2": grid},
                    drawn=dict(panes={"t1": t1, "t2": t2}, held_panes=[], wall=base_wall + .01),
                ))
        log_text = f"2 30 44 {walls[1] + .005}\n2 30 44 {walls[1] + 10.005}\n"
        (folder / "tui-t1.log").write_text(log_text)
        (folder / "tui-t2.log").write_text(log_text)
        record = dict(phases=[dict(name="main-hide"), dict(name="main-show")], frames=all_rows)
        return judge(folder, record, dict(tui=dict(panes=["t1", "t2"])))

    split_cases = [
        ("split clean", dict(), None),
        ("split gap drift", dict(gap_drift=10.), "split tile gap drifted"),
        ("split lost overlap", dict(separate=True), "lost vertical overlap"),
        ("rest grid mismatch", dict(mismatch_rest_grid=True, rest_jitter=0.1), "different PTY grids"),
        ("invalid beats gap drift", dict(gap_drift=10., blank_rest=True), "invalid:"),
    ]
    for name, kwargs, expected in split_cases:
        problem, summary = split_case(**kwargs)
        reason = problem and (problem if isinstance(problem, str) else problem["reason"])
        assert (expected is None and problem is None) or (expected and reason and expected in reason), \
            f"{name}: {problem} {summary}"
        if expected == "invalid:":
            assert isinstance(problem, str) and problem.startswith("invalid:"), f"{name}: {problem}"
        elif expected is None:
            assert summary.get("rest_grid_comparisons", 0) >= 2, f"{name}: {summary}"
    print(f"PASS rule 13: {len(cases) + len(split_cases)} cases")
