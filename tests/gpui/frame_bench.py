"""Frame-time benchmark: Godot and GPUI under the same terminal and Chromium load.

Result: `results.json` in --evidence, one entry per app and run, plus a
printed table with the median over runs. Lower `freeze_s` and `catch_up_s`
are better; `fps` and CPU describe the load.

Scenarios (each app on its own private server, hidden test display):

- `flood`: `yes ... | head -300000`. `catch_up_s` is how long frames keep
  coming after the shell finished writing, i.e. how late the last output
  reaches the screen. `worst_ms` is the longest gap while catching up.
- `color_tui`: a full-screen alternate-screen TUI redrawn every ~16 ms.
  `freeze_s` is how long until 10 frames in a row arrive < 100 ms apart.
- `four_panes`: three more panes, each printing 100k coloured cells.
- `chromium`: a new Chromium pane on about:blank, left alone. A static page
  should draw (almost) nothing: compare `fps` and app CPU.

Use `--zoom --apps gpui` (requires Pillow) to measure camera motion with 16, 32 and 100
unchanged terminals. Each size gets a cold and a warm three-second run.
Use `--flat-3d --max-panes 16` for the short Flat 3D comparison. Zoom
statistics cover the three seconds from the first drawable:
- `interval_p95_ms` / `interval_max_ms`: gaps between consecutive drawables taken.
- `presented_interval_p95_ms` / `presented_interval_max_ms`: gaps between
  consecutive display presentations, the stale frames a user sees.
- `first_present_ms`: first drawable to first presentation (startup latency,
  including drawables dropped before it); `tail_ms`: last presentation to the
  window's end. Neither counts as a stall.
- `dropped`: drawables taken in the window that never reached the display.
A display that reports zero presentation timestamps gets null display metrics.
Add `--progress` to also measure one terminal overwriting a single line at
60 Hz while the other terminals and the camera stay still.

The frame probe in screen_hook.m records every CAMetalLayer drawable each app
takes and when it reached the display, so both apps are measured alike.
`--runs 3 --apps gpui,godot` interleaves apps run by run, which keeps
background load comparable; report medians.

macOS only. Needs `godot` on PATH and release `gft` and `graffitty-gpui`.
"""
import argparse
from functools import partial
import json
import math
import statistics
import subprocess
import time
from pathlib import Path

import screen_checks as checks

FLOOD = 'yes "graffitty benchmark output line 0123456789" | head -300000'
TUI = ("printf '\\033[?1049h'; i=0; while [ $i -lt 300 ]; do awk -v f=$i 'BEGIN{printf \"\\033[H\";"
       "for(r=0;r<40;r++){for(c=0;c<10;c++)printf \"\\033[4%dm\\033[3%dm %06d \",(r+c+f)%8,(r+c+f+3)%8,f*r+c;"
       "printf \"\\033[0m\\n\"}}'; sleep 0.016; i=$((i+1)); done; printf '\\033[?1049l'")
CELLS = ("awk 'BEGIN{for(f=0;f<100000;f++){printf \"\\033[3%dm%07d graffitty \\033[0m\",f%8,f;"
         "if(f%6==5)print \"\"}}'")


def cpu_seconds(pid):
    """User + system CPU of one process, from ps (no extra dependencies)."""
    out = subprocess.run(["ps", "-o", "time=", "-p", str(pid)], capture_output=True, text=True).stdout.strip()
    if not out:
        return 0.
    parts = out.replace("-", ":").split(":")
    seconds = 0.
    for part in parts:
        seconds = seconds * 60 + float(part)
    return seconds


def command(app, name):
    for step in ("prefix", "colon", "text-" + name, "enter"):
        app.send(step)
        time.sleep(.15)


def measure(app, server, tag, action):
    pids = dict(app=app.process.pid, server=server.server.process.pid)
    before = {k: cpu_seconds(p) for k, p in pids.items()}
    started = time.time()
    app.send("perf-start")
    marks = action() or {}
    time.sleep(.5)
    app.send("perf-stop-" + tag)
    stopped = time.time()
    wall = stopped - started
    data = json.loads((app.dir / (tag + "-frames.json")).read_text())
    # Frame times are the app's media clock; marks are wall clock.
    offset = stopped - data["now"]
    frames = [t + offset for t, _ in data["frames"]]
    cpu = {k: round((cpu_seconds(p) - before[k]) / wall * 100) for k, p in pids.items()}
    presented = sorted({shown + offset for _, shown in data["frames"] if shown > 0})
    # presentedTime 0: the drawable never reached the display.
    dropped = sorted(taken + offset for taken, shown in data["frames"] if shown <= 0)
    return dict(frames=frames, presented=presented, dropped=dropped, wall=wall, cpu=cpu, **marks)


def stamp(path):
    return f'python3 -c "import time;print(time.time())" > {path}'


def scenarios(app, server):
    folder = app.folder
    results = {}
    app.send("size-780,500")
    time.sleep(2)
    server.type("PS1='$ '; clear")
    time.sleep(1.5)

    def flood():
        server.type(f"{stamp(folder / 'flood-start')}; {FLOOD}; {stamp(folder / 'flood-end')}")
        # The shell finishes in about 2 s; a loaded machine takes longer.
        for _ in range(300):
            if (folder / "flood-end").exists():
                break
            time.sleep(.1)
        time.sleep(4)
    results["flood"] = measure(app, server, "flood", flood)
    results["flood"]["end"] = float((folder / "flood-end").read_text())
    time.sleep(3)

    def tui():
        server.type(TUI)
        time.sleep(6)
    results["color_tui"] = measure(app, server, "color_tui", tui)
    time.sleep(4)

    for name in ("NewPaneRight", "NewPaneBelow", "NewPaneLeft"):
        command(app, name)
        time.sleep(1.5)

    def panes():
        for pane in server.topology()["panes"]:
            client = server.client()
            try:
                client.action("rpc", 1, method="pane.send", params=dict(target=f"t{pane['id']}", text=CELLS, enter=True))
            finally:
                client.socket.close()
        time.sleep(6)
    results["four_panes"] = measure(app, server, "four_panes", panes)

    command(app, "NewChromium")
    time.sleep(7)
    results["chromium"] = measure(app, server, "chromium", lambda: time.sleep(6))
    app.snap("chromium")
    return results


ZOOM_TEXT = r"""PS1=''; printf '\033[?25l'; clear; awk 'BEGIN{for(i=0;i<18;i++){for(j=0;j<6;j++)printf "\033[3%dm%07d ",1+(i+j)%7,i*53+j;print "\033[0m"}}'"""


# Start each grid from its own Main View. Adding panes can reset the
# camera, so carrying a relative zoom over from a smaller grid is unsafe.
GRIDS = {16: (4, 795), 32: (6, 825), 100: (10, 890)}


def check_grid(path, count):
    """Reject a disconnected or cropped workspace before recording FPS."""
    from PIL import Image

    columns, travel = GRIDS[count]
    scale = math.exp(-travel * .0024)
    rows = math.ceil(count / columns)
    with Image.open(path) as frame:
        pixels = frame.convert("RGB")
    for i in range(count):
        # Each pane prints 18 rows of ANSI colors. Sample its interior,
        # excluding pane edges, title controls and the outer status strip.
        x = 454 + (i % columns - (columns - 1) / 2) * 568 * scale
        y = 272 + (i // columns - (rows - 1) / 2) * 334 * scale
        dx, dy = 235 * scale, 120 * scale
        region = pixels.crop((round(x-dx), round(y-dy), round(x+dx), round(y+dy)))
        colors = region.getcolors(region.width * region.height)
        if sum(n for n, (r, g, b) in colors if r > b + 8 and g > b) < 3:
            raise RuntimeError(f"Missing terminal ink in grid cell {i+1}/{count}: {path}")


def prepare_grid(server, count):
    columns, _ = GRIDS[count]
    client = server.client()
    try:
        for _ in range(count - len(client.topology["panes"])):
            reply = client.action("create", 1, kind="pane")
            if "created" not in reply:
                raise RuntimeError(reply)
    finally:
        client.socket.close()
    time.sleep(.8)
    client = server.client()
    try:
        state = client.topology["workspace_state"]
        tab = state["layout"]["tabs"]["1"]
        tab.update(enabled=False, physics=False)
        if len(tab["windows"]) != count:
            raise RuntimeError(f"Expected {count} panes")
        rows = math.ceil(count / columns)
        for i, pane in enumerate(tab["windows"]):
            pane["rect"] = [454 + (i % columns - columns / 2) * 568,
                            231 + (i // columns - rows / 2) * 334, 530, 292]
        edit = dict(op="tab", tab=1, layout=tab, settings=None)
        reply = client.action("workspace_edit", 1, expected_revision=state["revision"], edit=edit)
        if "error" in reply:
            raise RuntimeError(reply)
        time.sleep(1.3)
    finally:
        client.socket.close()


def fill_grid(server):
    client = server.client()
    try:
        for pane in client.topology["panes"]:
            params = dict(target=f"t{pane['id']}", text=ZOOM_TEXT, enter=True)
            reply = client.action("rpc", 1, method="pane.send", params=params)
            if "error" in reply:
                raise RuntimeError(reply)
    finally:
        client.socket.close()


def zoom_scenarios(app, server, count, progress=False):
    results = {}
    _, travel = GRIDS[count]
    steps = [-min(100, travel - start) for start in range(0, travel, 100)]
    prepare_grid(server, count)
    for i, dy in enumerate(steps):
        app.send(f"cmdscroll-454,272,{dy},{2 if i else 1}")
    app.send("cmdscroll-454,272,0,4")
    time.sleep(.6)
    fill_grid(server)
    time.sleep(1.2)
    check_grid(app.snap(f"settled_{count}"), count)
    if progress:

        def update_line():
            server.type(r"""python3 -c 'import time;t=time.monotonic();exec("for i in range(240): print(chr(13),i,end=str(),flush=True); time.sleep(max(0,t+(i+1)/60-time.monotonic()))");print(" finished")'""")
            time.sleep(4.3)

        tag = f"progress_{count}"
        results[tag] = measure(app, server, tag, update_line)
        screen = server.screen()
        if "239 finished" not in screen:
            raise RuntimeError(f"Progress fixture did not finish, final rows: {screen.splitlines()[-4:]!r}")
    for phase in ("cold", "warm"):
        tag = f"zoom_{count}_{phase}"
        def cycle():
            app.send("zoom-cycle")
            time.sleep(3)
        results[tag] = measure(app, server, tag, cycle)
        time.sleep(.7)
    return results


ZOOM_WINDOW_S = 3


def interval_stats(timestamps):
    """p95 and max gap in ms between consecutive sorted timestamps."""
    gaps = sorted(1000 * (b - a) for a, b in zip(timestamps, timestamps[1:]))
    if not gaps:
        return None, None
    return round(gaps[math.ceil(.95 * len(gaps)) - 1], 2), round(gaps[-1], 2)


def zoom_metrics(data):
    # Callbacks may arrive out of order. Use the same three-second interval
    # from the first drawable on every run, excluding the settle delay.
    # Intervals are between frames inside the window only: the latency before
    # the first presentation and the quiet tail are reported on their own.
    start = min(data["frames"], default=0.)
    end = start + ZOOM_WINDOW_S
    taken = sorted(t for t in data["frames"] if start <= t < end)
    p95, worst = interval_stats(taken)
    row = dict(fps=round(len(taken) / ZOOM_WINDOW_S, 1), interval_p95_ms=p95, interval_max_ms=worst)
    presented = data["presented"]
    shown = sorted(t for t in presented if start <= t < end)
    p95, worst = interval_stats(shown)
    display = dict(
        presented_fps=round(len(shown) / ZOOM_WINDOW_S, 1),
        presented_interval_p95_ms=p95,
        presented_interval_max_ms=worst,
        first_present_ms=round(1000 * (shown[0] - start), 2) if shown else None,
        tail_ms=round(1000 * (end - shown[-1]), 2) if shown else None,
        dropped=sum(start <= t < end for t in data["dropped"]),
    )
    row.update({key: value if presented else None for key, value in display.items()})
    return row


def summary(run):
    out = {}
    for tag, r in run.items():
        if tag == "placement":
            continue
        t = r["frames"]
        row = dict(fps=round(len(t) / r["wall"], 1), app_cpu=r["cpu"]["app"], server_cpu=r["cpu"]["server"])
        if tag.startswith(("zoom_", "progress_")):
            row.update(zoom_metrics(r))
        if tag == "flood":
            done, worst = None, 0.
            for a, b in zip(t, t[1:]):
                if b > r["end"] and b - a > .4:
                    done = a
                    break
                worst = max(worst, b - a)
            row["catch_up_s"] = round((done or t[-1]) - r["end"], 2) if t else None
            row["worst_ms"] = round(worst * 1000)
        if tag == "color_tui":
            steady = next((i for i in range(len(t) - 10) if all(t[j + 1] - t[j] < .1 for j in range(i, i + 10))), None)
            row["freeze_s"] = None if steady is None else round(t[steady] - t[0], 2)
        out[tag] = row
    return out


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--evidence", type=Path, required=True, help="New folder for frame logs and results")
    parser.add_argument("--gpui", type=Path, default=checks.ROOT / "target/release/graffitty-gpui")
    parser.add_argument("--godot", default="godot", help="Godot executable; runs frontends/godot/project")
    parser.add_argument("--apps", default="gpui,godot")
    parser.add_argument("--runs", type=int, default=3)
    parser.add_argument("--zoom", action="store_true", help="Benchmark dense workspace zoom instead of output throughput")
    parser.add_argument("--progress", action="store_true", help="Include a stationary single-line progress workload with --zoom")
    parser.add_argument("--flat-3d", action="store_true", help="Use the Flat 3D workspace in both apps")
    parser.add_argument("--max-panes", type=int, choices=(16, 32, 100), default=100,
                        help="Stop the zoom benchmark after this pane count")
    args = parser.parse_args()
    if args.progress and not args.zoom:
        parser.error("--progress requires --zoom")
    if args.zoom:
        checks.PANE = (77, 18)
    evidence = args.evidence.resolve()
    # Frame timing needs the window on the hidden display at its size, not at
    # an exact height: a tiling window manager may push it down.
    placed = checks.placed_frame
    checks.placed_frame = lambda reply: (lambda f: (f[0], 100.) + tuple(f[2:]))(placed(reply))
    hook, commands = checks.prepare(evidence, args.godot, args.gpui)
    if args.flat_3d:
        commands["godot"].remove("--no-plugin")
        for command_line in commands.values():
            command_line.append("--plugin=flat-3d")

    results = {}
    for run in range(1, args.runs + 1):
        for name in args.apps.split(","):
            folder = evidence / name / f"run-{run}"
            if args.zoom:
                raw = {}
                for count in GRIDS:
                    if count <= args.max_panes:
                        steps = partial(zoom_scenarios, count=count, progress=args.progress)
                        raw.update(checks.session(name, commands[name], hook, folder / str(count), steps))
            else:
                raw = checks.session(name, commands[name], hook, folder, scenarios)
            results[f"{name}/run-{run}"] = summary(raw)
            (evidence / "results.json").write_text(json.dumps(results, indent=1))
    for name in args.apps.split(","):
        runs = [v for k, v in results.items() if k.startswith(name + "/")]
        print(name)
        for tag in runs[0]:
            keys = runs[0][tag].keys()
            medians = {k: statistics.median(r[tag][k] for r in runs if r[tag][k] is not None)
                       for k in keys if any(r[tag][k] is not None for r in runs)}
            print(f"  {tag:<11}", "  ".join(f"{k} {v}" for k, v in medians.items()))
    print(evidence / "results.json")


if __name__ == "__main__":
    main()
