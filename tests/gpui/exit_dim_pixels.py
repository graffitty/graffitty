#!/usr/bin/env python3
"""Developer only: an exited pane's dim cover on a light background, beside a live pane (macOS).

**Synthetic exit.** No shell exits: the server closes every exited session
(apps/server/src/lib.rs). The scripted bench instead flags t1 exited in the
UI only, from capture frame 8 (`GRAFFITTY_TEST_EXIT_FRAME=8`), so it draws
the exited cover over t1's last live frame. Both server panes must stay live.

Result: `<evidence>/exit-dim-pixels.json`. Exit 0: every take dimmed t1 to
the cover its world uses (terminal.rs `exited_dim`) and left the other pane
alone. Exit 1: a pixel check failed. Exit 2: a take cannot be judged (setup,
capture, a bench without the synthetic exit, or a pane the server lost).

    cargo build --locked --release -p graffitty-cli
    cargo build --locked --release -p graffitty-gpui --bin graffitty-gpui --features terminal-bench
    uv run --no-project --with websocket-client --with pillow --with numpy python tests/gpui/exit_dim_pixels.py \\
        --evidence <new dir outside the checkout>

`--paint retained|direct|both` (default both).
- `retained`: the macOS path. The live pane is drawn from retained ink once
  stable; an exited pane never retains ink, so t1 goes through a per-frame
  layer capture once flagged.
- `direct`: sets `GRAFFITTY_TEST_DIRECT_TEXT=static` (terminal_bench
  `DirectText`), so both panes paint as shipped Android does.
- `both`: runs the two takes and also compares them.

Self-test without an app, a server or a GPU: `python3 tests/gpui/exit_dim_pixels.py --self-test`.

<details><summary>What runs, per take</summary>

1. A new private server and XDG home in the take folder (scripted.py
   isolation and owner checks). Its one `/bin/sh` pane, t1, is split into two
   tiled panes (expand_pixels.split_tiled).
2. t1 fills itself white, the other pane pale blue, again on every resize
   (expand_pixels.paint). Both keep running.
3. `graffitty-gpui --bench-workspace` runs the scripted capture: 72 frames,
   no typed input, with `GRAFFITTY_TEST_EXIT_FRAME=8`. Its completion record
   must flag `synthetic_exit` on every frame starting at frame 8.
4. After the bench quits, the server must still list both panes, neither exited.

</details>

<details><summary>Checks (per take)</summary>

Each pane is sampled where its colour shows on frame 0. The take cannot be
judged (exit 2) unless the setup carries this file's label and light colours
(t1 white), and both panes show on frame 0 at comparable sizes (the smaller
at least half the larger), so a half-painted pane cannot shrink the sample.

- `live_before_exit`: before frame 8, both panes keep their colour (median within 3).
- `pixels_changed`: t1's median moves by more than 15 on some channel by the last frame.
- `dimmed`: t1 reaches its world's cover at frame 8 or 9. Flat 2D uses linear
  light (white → 179); Flat 3D uses a normal quad (white → 115).
- `stays_dimmed`: from then to the last frame it stays within 6 per channel.
- `uniform_dim`: on the last frame, at least 85% of t1's pixels are at the
  cover. The centred `[process exited]` text is small.
- `no_partial_dim`: no frame has between 10% and 85% of t1 at the cover.
- `notice`: from the dim frame on, t1 shows the white `[process exited]`
  notice (terminal.rs `paint_exited`): at least 12 pixels brighter than the
  cover by 30 on every channel, centred within 15% of t1's extent. Any other
  uniform dark overlay fails here.
- `live_unchanged`: on every frame the other pane keeps its colour (median
  within 3; at least 95% of pixels within 6).

With `--paint both`, `paths_agree` also requires the last frame's medians of
each pane to match between the two takes, within 3 per channel.

</details>

Limits: this is not a device result, and not a real process exit (the UI flag only).
Each frame records the number of direct text draws. The default viewport path
may still redraw a pane instead of reusing a cached texture. The notice check
ignores the outer band where the title and status bars add bright pixels.
Keep evidence local and outside the checkout.
"""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import unittest

ROOT = Path(__file__).resolve().parents[2]
for _path in (ROOT / "videos/gpui/recording", ROOT / "tests/gpui"):
    if str(_path) not in sys.path:
        sys.path.insert(0, str(_path))
import expand_pixels  # noqa: E402
import scripted  # noqa: E402

Invalid = expand_pixels.Invalid
FRAMES = 72
EXIT_FRAME = 8
# The bench flags this pane exited in the UI only (the private server's first pane).
EXIT_PANE = 1
EXIT_ENV = "GRAFFITTY_TEST_EXIT_FRAME"
SCRIPT = {"frames": FRAMES, "actions": []}
WORLDS = ("flat-2d", "flat-3d")
# main.rs: `look.linear_dim = self.world != World::Flat3D`.
COVER = {"flat-2d": "linear", "flat-3d": "normal"}
PAINTS = ("retained", "direct")
DIRECT_ENV = "GRAFFITTY_TEST_DIRECT_TEXT"
# Light pane colours, in pane id order: t1 first.
LIGHT = ((255, 255, 255), (204, 232, 255))
# terminal.rs `exited_dim`: 55% black.
DIM_ALPHA = 0.55
MASK = 10
LIVE = 3
TOL = 6
CHANGED = 15
MIN_AREA = 0.02
# The flag is set before frame 8 draws; allow one frame for the scene to follow.
MAX_DIM_FRAMES = 1
# `paint_exited` draws white `[process exited]` text centred on the cover.
NOTICE_PIXELS = 12
NOTICE_LIFT = 2 * CHANGED
NOTICE_CENTRE = 0.15
# A tiled split: neither pane's sample is less than half the other's.
AREA_BALANCE = 0.5
UNIFORM = 0.85
PARTIAL = 0.10
LIVE_SHARE = 0.95
RESULT = "exit-dim-pixels.json"
SETUP = "setup.json"
LABEL = "synthetic exit: UI flag only, the shell keeps running"


def _linear(c):
    c /= 255
    return c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4


def _srgb(v):
    v = 12.92 * v if v <= 0.0031308 else 1.055 * v ** (1 / 2.4) - 0.055
    return round(v * 255)


def cover(rgb, model):
    """`rgb` under the exited cover: `normal` scales sRGB, `linear` scales linear light."""
    keep = 1 - DIM_ALPHA
    if model == "normal":
        return tuple(round(c * keep) for c in rgb)
    if model == "linear":
        return tuple(_srgb(_linear(c) * keep) for c in rgb)
    raise ValueError(f"Unknown cover {model!r}")


# --- Capture -----------------------------------------------------------------


def fill_panes(checks, local, ids):
    """Light colours in pane id order (t1 white). Returns {id: rgb}."""
    colours = dict(zip(ids, LIGHT))
    client = checks.PrivateClient(local, scripted.WORKSPACE, timeout=30)
    try:
        for pid, rgb in colours.items():
            reply = client.action("rpc", pid, method="pane.send",
                                  params={"target": f"t{pid}", "text": expand_pixels.paint(rgb), "enter": True})
            if "error" in reply:
                raise Invalid(f"pane.send failed for t{pid}: {reply}")
    finally:
        client.socket.close()
    expand_pixels.time.sleep(expand_pixels.FILL_SETTLE)
    return colours


def server_panes(checks, local):
    """{pane id: exited} from the private server once the bench quits."""
    panes = expand_pixels._panes(checks, local)["panes"]
    if any("exited" not in pane for pane in panes):
        raise Invalid("The server topology does not report exited panes")
    return {pane["id"]: bool(pane["exited"]) for pane in panes}


def capture(gpui: Path, evidence: Path, *, plugin: str, paint: str) -> dict:
    """Run one take into the new folder `evidence`. Returns its setup."""
    if plugin not in WORLDS or paint not in PAINTS:
        raise Invalid(f"Unknown take {plugin!r} / {paint!r}")
    script = scripted.parse_script(json.dumps(SCRIPT).encode())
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
            ids = expand_pixels.split_tiled(checks, local)
            if ids[0] != EXIT_PANE:
                raise Invalid(f"The split panes are {ids}; the synthetic exit flags t{EXIT_PANE}")
            colours = fill_panes(checks, local, ids)
            env.update({scripted.SCRIPT_ENV: str(script_path.resolve()), scripted.GRID_ENV: str(frames.resolve()),
                        EXIT_ENV: str(EXIT_FRAME)})
            if paint == "direct":
                env[DIRECT_ENV] = "static"
            scripted.check_owner(private.descriptor, env, private.process.pid)
            command = [str(gpui), f"--workspace={scripted.WORKSPACE}", f"--plugin={plugin}", "--bench-workspace",
                       f"--session-connection={private.descriptor}"]
            log_path = evidence / "app.log"
            with log_path.open("w") as log:
                try:
                    subprocess.run(command, env=env, timeout=scripted.APP_TIMEOUT, stdout=log,
                                   stderr=subprocess.STDOUT, check=True)
                except subprocess.CalledProcessError as error:
                    raise Invalid(f"The bench failed ({error.returncode}); see {log_path}") from error
            panes = server_panes(checks, local)
    finally:
        if checks.live_layout_hash() != before:
            raise RuntimeError(f"The live layout {checks.LIVE_LAYOUT} changed during capture")
    setup = {"label": LABEL, "plugin": plugin, "paint": paint,
             "panes": {str(pid): list(rgb) for pid, rgb in colours.items()},
             "synthetic_exit": {"frame": EXIT_FRAME, "pane": EXIT_PANE},
             "server_exited": {str(pid): value for pid, value in panes.items()}}
    (evidence / SETUP).write_text(json.dumps(setup, indent=2) + "\n")
    return setup


# --- Verification --------------------------------------------------------------


def pane_stats(pixels, mask, targets):
    """The pane's median colour, and the share of its pixels within TOL of each target."""
    import numpy as np

    values = pixels[mask]
    median = [int(v) for v in np.median(values, axis=0).round()]
    shares = {name: round(float((np.abs(values - np.array(rgb)).max(axis=1) <= TOL).mean()), 5)
              for name, rgb in targets.items()}
    return median, shares


def geometry(mask):
    """A sample's centre and extent (2nd to 98th percentile), so stray pixels barely move them."""
    import numpy as np

    ys, xs = np.nonzero(mask)
    centre = (float(xs.mean()), float(ys.mean()))
    extent = tuple(max(1.0, float(np.percentile(v, 98) - np.percentile(v, 2))) for v in (xs, ys))
    return centre, extent


def notice(pixels, mask, cover_rgb, centre, extent):
    """Pixels of the exited notice in `mask`, and their centre's offset as a share of the extent."""
    import numpy as np

    bright = mask & (pixels.min(axis=2) >= max(cover_rgb) + NOTICE_LIFT)
    # The initial white mask also picks up title and status bar lettering.
    # Exclude the outer band before measuring the notice's centroid.
    ys, xs = np.nonzero(bright)
    inner = (np.abs(xs - centre[0]) <= 0.4 * extent[0]) & (np.abs(ys - centre[1]) <= 0.4 * extent[1])
    xs, ys = xs[inner], ys[inner]
    count = len(xs)
    if not count:
        return 0, None
    offset = [round(abs(float(xs.mean()) - centre[0]) / extent[0], 4),
              round(abs(float(ys.mean()) - centre[1]) / extent[1], 4)]
    return count, offset


def near(a, b, tolerance):
    return all(abs(x - y) <= tolerance for x, y in zip(a, b))


def check_take(setup, record):
    """The take is the synthetic exit on two live server panes. Returns (exited, live)."""
    colours = setup["panes"]
    if len(colours) != 2 or str(EXIT_PANE) not in colours:
        raise Invalid(f"The take's panes {sorted(colours)} do not include t{EXIT_PANE} and one other")
    live = int(next(pid for pid in colours if pid != str(EXIT_PANE)))
    if setup.get("label") != LABEL:
        raise Invalid(f"The setup label {setup.get('label')!r} is not this check's")
    # Dark colours would make the cover, the notice and the two worlds' covers indistinct.
    if [colours[str(EXIT_PANE)], colours[str(live)]] != [list(LIGHT[0]), list(LIGHT[1])]:
        raise Invalid(f"The take's pane colours {colours} are not {LIGHT} (t{EXIT_PANE} first)")
    server = setup.get("server_exited", {})
    if sorted(server) != sorted(colours) or any(server.values()):
        raise Invalid(f"The server must keep both panes live; it reports exited {server}")
    want = {"frame": EXIT_FRAME, "pane": EXIT_PANE}
    frames = record.get("records")
    if not isinstance(frames, list) or not all(isinstance(frame, dict) for frame in frames):
        raise Invalid("Missing or malformed frame records")
    marks = [frame.get("synthetic_exit") for frame in frames]
    if setup.get("synthetic_exit") != want or len(marks) != FRAMES or any(
        mark is not (i >= EXIT_FRAME) for i, mark in enumerate(marks)
    ):
        raise Invalid(f"The bench record must mark a synthetic exit from frame {EXIT_FRAME} on: "
                      f"build a bench that reads {EXIT_ENV}")
    return EXIT_PANE, live


def measure(evidence: Path) -> dict:
    """Pixel checks for a finished take. Raises Invalid when it cannot be judged."""
    import numpy as np

    setup = json.loads((evidence / SETUP).read_text())
    plugin, paint = setup.get("plugin"), setup.get("paint")
    if plugin not in WORLDS or paint not in PAINTS:
        raise Invalid(f"Unknown take {plugin!r} / {paint!r}")
    folder = evidence / scripted.FRAMES
    try:
        size = scripted.check_frames(folder, FRAMES)
        record = json.loads((folder / scripted.COMPLETION).read_text())
    except (OSError, ValueError) as error:
        raise Invalid(str(error)) from error
    if not isinstance(record, dict):
        raise Invalid("The completion record is not an object")
    exited, live = check_take(setup, record)
    # The common checker accepts only standard scripted capture fields.
    for frame in record["records"]:
        del frame["synthetic_exit"]
        draws = frame.pop("direct_paints", None)
        if type(draws) is not int or draws < 0 or (draws > 0) != (paint == "direct"):
            raise Invalid(f"Frame {frame.get('index')} reports {draws} direct paints for {paint}")
    colours = {int(pid): tuple(rgb) for pid, rgb in setup["panes"].items()}
    focused = record.get("pane")
    if isinstance(focused, bool) or focused not in colours:
        raise Invalid(f"The completion pane {focused!r} is not one of the split panes {sorted(colours)}")
    try:
        capture = scripted.check_completion(record, scripted.parse_script(json.dumps(SCRIPT).encode()), focused, size)
    except ValueError as error:
        raise Invalid(str(error)) from error
    model = COVER[plugin]
    other_model = "normal" if model == "linear" else "linear"
    expected = cover(colours[exited], model)
    names = scripted.frame_names(FRAMES)
    start = expand_pixels.load(folder, names[0])
    masks = {pid: np.abs(start - np.array(rgb)).max(axis=2) <= MASK for pid, rgb in colours.items()}
    areas = {pid: float(mask.mean()) for pid, mask in masks.items()}
    if min(areas.values()) < MIN_AREA:
        raise Invalid(f"Frame 0 lacks a pane colour: {', '.join(f't{p} {a:.2%}' for p, a in areas.items())}")
    if min(areas.values()) < AREA_BALANCE * max(areas.values()):
        raise Invalid(f"Frame 0 shows uneven panes: {', '.join(f't{p} {a:.2%}' for p, a in areas.items())}")
    centre, extent = geometry(masks[exited])
    rows = []
    for index, name in enumerate(names):
        pixels = start if index == 0 else expand_pixels.load(folder, name)
        exited_median, exited_share = pane_stats(pixels, masks[exited], {"live": colours[exited], "cover": expected})
        live_median, live_share = pane_stats(pixels, masks[live], {"live": colours[live]})
        # Before the exit the whole white pane would count as notice.
        shown, offset = notice(pixels, masks[exited], expected, centre, extent) if index >= EXIT_FRAME else (None, None)
        rows.append({"index": index, "image": name, "exited_median": exited_median,
                     "exited_live_share": exited_share["live"], "exited_cover_share": exited_share["cover"],
                     "notice_pixels": shown, "notice_offset": offset,
                     "live_median": live_median, "live_share": live_share["live"]})
    dim = next((row["index"] for row in rows[EXIT_FRAME:] if near(row["exited_median"], expected, TOL)), None)
    last = rows[-1]
    checks = {
        "live_before_exit": all(near(row["exited_median"], colours[exited], LIVE)
                                and near(row["live_median"], colours[live], LIVE) for row in rows[:EXIT_FRAME]),
        "pixels_changed": not near(last["exited_median"], colours[exited], CHANGED),
        "dimmed": dim is not None and dim - EXIT_FRAME <= MAX_DIM_FRAMES,
        "stays_dimmed": dim is not None and all(near(row["exited_median"], expected, TOL) for row in rows[dim:]),
        "uniform_dim": last["exited_cover_share"] >= UNIFORM,
        "no_partial_dim": all(not PARTIAL < row["exited_cover_share"] < UNIFORM for row in rows),
        "notice": dim is not None and all(row["notice_pixels"] >= NOTICE_PIXELS
                                          and max(row["notice_offset"]) <= NOTICE_CENTRE for row in rows[dim:]),
        "live_unchanged": all(near(row["live_median"], colours[live], LIVE) and row["live_share"] >= LIVE_SHARE
                              for row in rows),
    }
    return {"label": LABEL, "plugin": plugin, "paint": paint, "capture": capture,
            "exited": exited, "live": live, "focused": focused,
            "cover": model, "expected": list(expected),
            "other_cover": {"model": other_model, "rgb": list(cover(colours[exited], other_model))},
            "dim_frame": dim, "last": {key: last[key] for key in ("exited_median", "live_median")},
            "checks": checks, "passed": all(checks.values()), "frames": rows}


def compare(takes):
    """`paths_agree`: retained and direct end on the same pane colours."""
    retained, direct = takes["retained"], takes["direct"]
    agree = all(near(retained["last"][key], direct["last"][key], LIVE) for key in ("exited_median", "live_median"))
    return {"paths_agree": agree, "retained": retained["last"], "direct": direct["last"]}


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--evidence", type=Path, help="new private folder outside the checkout")
    parser.add_argument("--plugin", choices=WORLDS, default="flat-2d", help="world (default flat-2d)")
    parser.add_argument("--paint", choices=(*PAINTS, "both"), default="both",
                        help="macOS retained ink, Android-style direct paint, or both (default)")
    parser.add_argument("--gpui", type=Path, default=ROOT / "target/release/graffitty-gpui",
                        help="release graffitty-gpui built with --features terminal-bench")
    parser.add_argument("--server", type=Path, default=ROOT / "target/release/gft", help="release gft")
    parser.add_argument("--verify-only", action="store_true", help="re-measure existing takes")
    parser.add_argument("--self-test", action="store_true", help="run this file's tests and exit")
    args = parser.parse_args(argv)
    if args.self_test:
        tests = unittest.main(module=__name__, argv=[sys.argv[0]], exit=False)
        return 0 if tests.result.wasSuccessful() else 1
    if args.evidence is None:
        parser.error("--evidence is required")
    evidence = args.evidence.resolve()
    if evidence.is_relative_to(ROOT):
        parser.error("Choose a private evidence folder outside the checkout")
    paints = PAINTS if args.paint == "both" else (args.paint,)
    if not args.verify_only:
        if sys.platform != "darwin":
            parser.error("The capture uses the macOS bench window")
        if evidence.exists():
            parser.error(f"{evidence} already exists; choose a new folder")
        os.environ["GRAFFITTY_TEST_SERVER"] = str(args.server.resolve(strict=True))
        scripted.new_private_folder(evidence)
        try:
            for paint in paints:
                capture(args.gpui.resolve(strict=True), evidence / paint, plugin=args.plugin, paint=paint)
        except Invalid as error:
            print(f"Cannot judge: {error}", file=sys.stderr)
            return 2
    try:
        takes = {paint: measure(evidence / paint) for paint in paints}
    except (Invalid, OSError, KeyError) as error:
        print(f"Cannot judge: {error}", file=sys.stderr)
        return 2
    result = {"label": LABEL, "takes": takes, "passed": all(take["passed"] for take in takes.values())}
    if len(takes) == 2:
        result["compare"] = compare(takes)
        result["passed"] = result["passed"] and result["compare"]["paths_agree"]
    (evidence / RESULT).write_text(json.dumps(result, indent=1) + "\n")
    print(json.dumps({"label": LABEL, "passed": result["passed"],
                      **({"compare": result["compare"]} if "compare" in result else {}),
                      **{paint: {"checks": take["checks"], "cover": take["cover"], "expected": take["expected"],
                                 "last": take["last"], "dim_frame": take["dim_frame"]}
                         for paint, take in takes.items()},
                      "result": str(evidence / RESULT)}))
    return 0 if result["passed"] else 1


# --- Self-test (no app, server or GPU) -------------------------------------------


def _write_take(folder, *, plugin="flat-2d", paint="retained", model=None, dim_at=EXIT_FRAME, partial=None,
                live_shift=0, focused=2, server=None, synthetic=True, notice_at=(19, 15), label=LABEL,
                colours=None, t1_rows=None):
    """A synthetic take: t1 white on the left, t2 pale blue on the right, on a dark window."""
    import numpy as np
    from PIL import Image

    colours = colours or dict(zip((1, 2), LIGHT))
    folder.mkdir(parents=True)
    frames = folder / scripted.FRAMES
    frames.mkdir()
    size = (80, 40)
    dimmed = cover(colours[EXIT_PANE], model or COVER[plugin])
    halves = {1: (t1_rows or slice(4, 36), slice(4, 38)), 2: (slice(4, 36), slice(42, 76))}
    for index, name in enumerate(scripted.frame_names(FRAMES)):
        image = np.full((size[1], size[0], 3), 30, dtype=np.uint8)
        for pid, (rows, cols) in halves.items():
            rgb = colours[pid]
            if pid == EXIT_PANE and index >= dim_at:
                rgb = dimmed
            elif pid != EXIT_PANE and index >= EXIT_FRAME:
                rgb = tuple(max(0, c - live_shift) for c in rgb)
            image[rows, cols] = rgb
            if pid == EXIT_PANE and partial is not None and index >= dim_at:
                # Only the top `partial` share of the pane is covered.
                top = rows.start + round((rows.stop - rows.start) * partial)
                image[top:rows.stop, cols] = colours[pid]
            if pid == EXIT_PANE and notice_at is not None and index >= dim_at:
                # The `[process exited]` text: a white bar, 2 rows by 12 columns.
                y, x = notice_at
                image[y:y + 2, x:x + 12] = (255, 255, 255)
        Image.fromarray(image).save(frames / name)
    want = {"frame": EXIT_FRAME, "pane": EXIT_PANE}
    record = {
        "pane": focused, "workspace": scripted.WORKSPACE, "pixels_per_point": 1.0,
        "viewport": list(size), "frames": FRAMES, "actions": 0, "clock": scripted.CLOCK, "renderer": "wgpu",
        "records": [{"index": i, "image": name, "sim_ms": i * 1000 / 60, "inputs": 0}
                    for i, name in enumerate(scripted.frame_names(FRAMES))],
    }
    if synthetic:
        for frame in record["records"]:
            frame["synthetic_exit"] = frame["index"] >= EXIT_FRAME
            frame["direct_paints"] = 2 if paint == "direct" else 0
    (frames / scripted.COMPLETION).write_text(json.dumps(record))
    (folder / SETUP).write_text(json.dumps({
        "label": label, "plugin": plugin, "paint": paint,
        "panes": {str(p): list(c) for p, c in colours.items()}, "synthetic_exit": want,
        "server_exited": server or {"1": False, "2": False}}))
    return folder


def _have_pixels():
    try:
        import numpy  # noqa: F401
        from PIL import Image  # noqa: F401
    except ImportError:
        return False
    return True


class CoverTests(unittest.TestCase):
    def test_white_keeps_the_light_terminal_rs_documents(self):
        self.assertEqual(cover((255, 255, 255), "normal"), (115, 115, 115))
        self.assertEqual(cover((255, 255, 255), "linear"), (179, 179, 179))
        self.assertEqual(cover((0, 0, 0), "linear"), (0, 0, 0))
        with self.assertRaises(ValueError):
            cover((1, 2, 3), "hdr")

    def test_each_world_names_its_cover(self):
        self.assertEqual(COVER, {"flat-2d": "linear", "flat-3d": "normal"})

    def test_the_script_types_nothing(self):
        script = scripted.parse_script(json.dumps(SCRIPT).encode())
        self.assertEqual(sum(scripted.inputs_per_frame(script)), 0)
        self.assertEqual(script["frames"], FRAMES)


@unittest.skipUnless(_have_pixels(), "needs numpy and pillow")
class MeasureTests(unittest.TestCase):
    def setUp(self):
        import tempfile

        self.tmp = Path(self.enterContext(tempfile.TemporaryDirectory()))

    def take(self, name="take", **options):
        return measure(_write_take(self.tmp / name, **options))

    def test_a_linear_cover_on_t1_in_flat_2d_passes(self):
        result = self.take()
        self.assertTrue(result["passed"], result["checks"])
        self.assertEqual((result["exited"], result["live"], result["dim_frame"]), (1, 2, EXIT_FRAME))
        self.assertEqual(result["expected"], [179, 179, 179])
        self.assertEqual(result["label"], LABEL)

    def test_t1_is_the_exited_pane_whichever_pane_is_focused(self):
        result = self.take(focused=1)
        self.assertTrue(result["passed"], result["checks"])
        self.assertEqual((result["exited"], result["focused"]), (1, 1))

    def test_flat_3d_expects_the_normal_cover(self):
        self.assertTrue(self.take(plugin="flat-3d")["passed"])
        result = self.take("wrong", plugin="flat-3d", model="linear")
        self.assertFalse(result["checks"]["dimmed"])
        self.assertEqual(result["other_cover"], {"model": "linear", "rgb": [179, 179, 179]})

    def test_the_wrong_cover_a_late_dim_or_no_change_fails(self):
        self.assertFalse(self.take(model="normal")["checks"]["dimmed"])
        late = self.take("late", dim_at=EXIT_FRAME + MAX_DIM_FRAMES + 1)
        self.assertFalse(late["checks"]["dimmed"])
        self.assertTrue(late["checks"]["pixels_changed"])
        never = self.take("never", dim_at=FRAMES)
        self.assertFalse(never["checks"]["pixels_changed"])
        self.assertFalse(never["checks"]["dimmed"])

    def test_an_early_dim_fails(self):
        self.assertFalse(self.take(dim_at=EXIT_FRAME - 2)["checks"]["live_before_exit"])

    def test_a_partial_cover_fails(self):
        result = self.take(partial=0.5)
        self.assertFalse(result["checks"]["uniform_dim"])
        self.assertFalse(result["checks"]["no_partial_dim"])

    def test_a_changed_live_pane_fails(self):
        self.assertFalse(self.take(live_shift=20)["checks"]["live_unchanged"])

    def test_a_server_exit_cannot_be_judged(self):
        for server in ({"1": True, "2": False}, {"1": False}):
            with self.subTest(server=server), self.assertRaisesRegex(Invalid, "keep both panes live"):
                self.take(f"s{len(server)}{server.get('1')}", server=server)

    def test_direct_mode_requires_a_real_direct_paint_in_each_frame(self):
        folder = _write_take(self.tmp / "wrong-mode", paint="direct")
        record = folder / scripted.FRAMES / scripted.COMPLETION
        data = json.loads(record.read_text())
        data["records"][EXIT_FRAME]["direct_paints"] = 0
        record.write_text(json.dumps(data))
        with self.assertRaisesRegex(Invalid, "0 direct paints"):
            measure(folder)

    def test_a_bench_without_the_synthetic_exit_cannot_be_judged(self):
        with self.assertRaisesRegex(Invalid, EXIT_ENV):
            self.take(synthetic=False)

    def test_a_dark_overlay_without_the_exited_notice_fails(self):
        # The right grey everywhere, but no `[process exited]`: another overlay, not the exit cover.
        result = self.take(notice_at=None)
        self.assertFalse(result["checks"]["notice"])
        self.assertFalse(result["passed"])
        for check in ("dimmed", "stays_dimmed", "uniform_dim", "no_partial_dim", "live_unchanged"):
            self.assertTrue(result["checks"][check], check)
        self.assertEqual(result["frames"][EXIT_FRAME]["notice_pixels"], 0)

    def test_bright_bars_on_both_edges_do_not_count_as_a_centred_notice(self):
        import numpy as np

        mask = np.ones((100, 100), dtype=bool)
        pixels = np.full((100, 100, 3), 115, dtype=np.uint8)
        pixels[[0, -1]] = 255
        self.assertEqual(notice(pixels, mask, [115] * 3, *geometry(mask)), (0, None))
        pixels[49:51, 44:56] = 255
        self.assertEqual(notice(pixels, mask, [115] * 3, *geometry(mask)), (24, [0., 0.]))

    def test_the_notice_must_be_centred_and_measured_only_after_the_exit(self):
        corner = self.take("corner", notice_at=(5, 5))
        self.assertFalse(corner["checks"]["notice"])
        result = self.take("centred")
        self.assertTrue(result["checks"]["notice"])
        self.assertEqual(result["frames"][EXIT_FRAME]["notice_pixels"], 24)
        self.assertLessEqual(max(result["frames"][-1]["notice_offset"]), NOTICE_CENTRE)
        self.assertIsNone(result["frames"][EXIT_FRAME - 1]["notice_pixels"])

    def test_a_setup_from_another_check_or_with_other_colours_cannot_be_judged(self):
        with self.assertRaisesRegex(Invalid, "label"):
            self.take("label", label="something else")
        dark = {1: (40, 40, 40), 2: LIGHT[1]}
        with self.assertRaisesRegex(Invalid, "colours"):
            self.take("dark", colours=dark)

    def test_a_half_painted_exited_pane_cannot_be_judged(self):
        # On frame 0 only a strip of t1 is white: the sample would be too small to speak for the pane.
        with self.assertRaisesRegex(Invalid, "uneven"):
            self.take("strip", t1_rows=slice(4, 14), notice_at=(6, 15))

    def test_retained_and_direct_must_end_alike(self):
        same = {"retained": self.take("r"), "direct": self.take("d", paint="direct")}
        self.assertTrue(compare(same)["paths_agree"])
        other = {"retained": same["retained"], "direct": self.take("n", paint="direct", plugin="flat-3d")}
        self.assertFalse(compare(other)["paths_agree"])


class LaunchTests(unittest.TestCase):
    """Reuses expand_pixels' private server and client fakes. Both panes stay live."""

    def setUp(self):
        from unittest import mock
        import tempfile
        import types

        fake_client = expand_pixels._FakeClient
        fake_client.panes, fake_client.enabled, fake_client.sent, fake_client.edits = [1], False, [], []

        class Client(fake_client):
            def __init__(self, *args, **kwargs):
                super().__init__(*args, **kwargs)
                for pane in self.topology["panes"]:
                    pane["exited"] = False

        def isolated_env(folder):
            (folder / "config/graffitty").mkdir(parents=True)
            (folder / "config/graffitty/client.toml").write_text("")
            return {"HOME": str(folder / "home"), "XDG_STATE_HOME": str(folder / "state")}

        fake = types.SimpleNamespace(isolated_env=isolated_env, PrivateServer=expand_pixels._FakeServer,
                                     PrivateClient=Client, live_layout_hash=lambda: "same",
                                     LIVE_LAYOUT=Path("layout"))
        self.enterContext(mock.patch.dict(sys.modules, {"screen_checks": fake}))
        self.enterContext(mock.patch.object(expand_pixels.time, "sleep"))
        self.tmp = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        self.mock = mock
        self.sent = fake_client.sent

    def run_capture(self, paint):
        seen = {}

        def app(command, env, timeout, **_):
            seen.update(command=command, env=env)
        with self.mock.patch.object(subprocess, "run", side_effect=app):
            setup = capture(Path("/gpui"), self.tmp / paint, plugin="flat-2d", paint=paint)
        return setup, seen

    def test_retained_runs_the_synthetic_exit_alone_on_the_private_server(self):
        setup, seen = self.run_capture("retained")
        env = seen["env"]
        self.assertEqual(env[EXIT_ENV], "8")
        self.assertNotIn(DIRECT_ENV, env)
        self.assertFalse(set(env) & set(scripted.OTHER_MODES))
        self.assertEqual(json.loads(Path(env[scripted.SCRIPT_ENV]).read_text()), SCRIPT)
        self.assertEqual(seen["command"], ["/gpui", "--workspace=Scripted", "--plugin=flat-2d", "--bench-workspace",
                                           f"--session-connection={expand_pixels._FakeServer.started.descriptor}"])
        self.assertEqual(setup["panes"], {"1": list(LIGHT[0]), "2": list(LIGHT[1])})
        # The panes paint and keep running: nothing makes a shell exit.
        texts = [p["params"]["text"] for _, p in self.sent]
        self.assertEqual(texts, [expand_pixels.paint(LIGHT[0]), expand_pixels.paint(LIGHT[1])])
        self.assertTrue(all("exit" not in text and "read" not in text for text in texts))
        self.assertEqual(setup["server_exited"], {"1": False, "2": False})
        self.assertEqual(setup["synthetic_exit"], {"frame": EXIT_FRAME, "pane": EXIT_PANE})
        self.assertEqual(setup["label"], LABEL)

    def test_direct_adds_only_the_static_direct_text_mode(self):
        _, seen = self.run_capture("direct")
        self.assertEqual(seen["env"][DIRECT_ENV], "static")
        self.assertEqual(seen["env"][EXIT_ENV], "8")
        self.assertFalse(set(seen["env"]) & set(scripted.OTHER_MODES))

    def test_unknown_takes_and_checkout_evidence_are_refused(self):
        with self.mock.patch.object(subprocess, "run") as run, self.assertRaises(Invalid):
            capture(Path("/gpui"), self.tmp / "x", plugin="world", paint="retained")
        run.assert_not_called()
        with self.assertRaises(SystemExit), self.mock.patch("sys.stderr"):
            main(["--evidence", str(ROOT / "tmp-exit-dim")])
        self.assertFalse((ROOT / "tmp-exit-dim").exists())


if __name__ == "__main__":
    sys.exit(main())
