"""Run command-line commands in Godot and GPUI and record what each one did.

Uses screen_checks.py's isolated server, 860x540 window and input hook. Each
scenario gets a fresh server per app. Every command waits for 2 s of physical
input idle first, then runs through the command line (prefix, `:`, name,
Enter) with 2 s to settle. A run is invalid, and rerun up to 3 times, when the
shell setup is missing, the main window moves, or OCR does not find the typed
name on the command line. Each step records whether the window was key and
which app was in front; input reaches the window either way. Any change to the user's own
`list-docks.json` fails the whole check.

Scenarios (`--scenarios`, default all):

- `prompts`: a prompt with OSC 133 marks, three commands whose output is
  longer than the pane, then PreviousPrompt, PreviousPrompt, NextPrompt.
  Captures after each.
- `font`: IncreaseFontSize twice, DecreaseFontSize, ResetFontSize. Records the
  server's pane size and the shell's `stty size` after each.
- `quickselect`: a URL, a path and a hash on screen, QuickSelect, then `a`.
  Records the clipboard text it copies; the user's clipboard text is restored.
- `panels`: PaneStatus, ResourceMonitor, Notifications and Agents, each run
  twice. Captures the window and pane grid after each run. Checks that the
  bottom Resource Monitor shrinks the terminal vertically and restores it on close.

Compare `results.json` and the PNGs under each scenario folder; other
windows are saved as `TAG-wNUMBER.png`.
"""
import argparse
import difflib
import json
import re
import subprocess
import time
from pathlib import Path

from PIL import Image

from screen_checks import ROOT, Invalid, idle_ms, placed_frame, prepare, session

PLACED = (100., 100., 860., 540.)


def front_app():
    return subprocess.run(["lsappinfo", "info", "-only", "name", "-app", "front"],
                          capture_output=True, text=True).stdout.strip()


def check(app, reply):
    """The main window must stay at its placed frame. The hook sends events to
    the window itself, so they arrive even when another app is in front and
    the window cannot become key; OCR of the typed name checks delivery."""
    if placed_frame(reply) != PLACED:
        raise Invalid(f"main window frame {reply['frame']} key {reply['key']} active {reply['active']} "
                      f"key window {reply['key_window']}; front app {front_app()}")


def typed(path, name):
    """OCR the command line row of a device-resolution capture: the typed name must be there."""
    image = Image.open(path).convert("L")
    w, h = image.size
    image.crop((0, h - 120, w // 2, h)).resize((w, 240)).save(path.with_suffix(".line.png"))
    text = subprocess.run(["tesseract", str(path.with_suffix(".line.png")), "-", "--psm", "6"],
                          capture_output=True, text=True).stdout
    words = re.findall(r"[A-Za-z]+", text)
    return any(difflib.SequenceMatcher(None, word.lower(), name.lower()).ratio() >= .8 for word in words)


def command(app, log, name, settle=2.):
    started = time.monotonic()
    while idle_ms() < 2000 and time.monotonic() - started < 120:
        time.sleep(.2)
    step = dict(name=name, idle_ms=round(idle_ms()), waited_ms=round((time.monotonic() - started) * 1000))
    reply = app.send("noop")
    step.update(key=reply["key"], front=front_app())
    check(app, reply)
    app.send("prefix")
    time.sleep(.35)
    app.send("colon")
    time.sleep(.35)
    app.send("text-" + name)
    time.sleep(.35)
    tag = f"{len(log) + 1:02d}-search-{name}"
    app.send("snap2x-" + tag)
    search = app.dir / (tag + ".png")
    if not typed(search, name):
        raise Invalid(f"typed name {name} not on the command line: {search}")
    app.send("enter")
    time.sleep(settle)
    step["shot"] = f"{len(log) + 1:02d}-{name}"
    reply = app.send("snap-" + step["shot"])
    check(app, reply)
    step["others"] = [(w["title"], w["frame"]) for w in reply["others"]]
    log.append(step)
    return step


def pane(server):
    return server.topology()["panes"][0]


def prompts(app, server):
    log = []
    # OSC 133 prompt marks, as shell integration writes them.
    server.type(r"PS1='\[\e]133;A\a\]p> \[\e]133;B\a\]'; clear")
    time.sleep(.6)
    for letter in "abc":
        server.type(f"seq 1 30 | sed s/^/{letter}/")
        time.sleep(.8)
    app.snap("00-start")
    for name in ("PreviousPrompt", "PreviousPrompt", "NextPrompt"):
        command(app, log, name)
    return dict(steps=log)


def font(app, server):
    log = []
    server.type("clear")
    time.sleep(.5)
    initial = pane(server)
    initial_grid = [initial["columns"], initial["rows"]]
    steps = []
    for name in ("IncreaseFontSize", "IncreaseFontSize", "DecreaseFontSize", "ResetFontSize"):
        step = command(app, log, name)
        server.type("stty size")
        time.sleep(.6)
        lines = [line for line in server.screen().splitlines() if line.strip()]
        p = pane(server)
        step.update(pane=[p["columns"], p["rows"]], stty=lines[-2] if len(lines) > 1 else None)
        assert step["stty"] == f"{p['rows']} {p['columns']}", step
        steps.append(step)
    larger = steps[1]["pane"]
    assert larger[0] < initial_grid[0] and larger[1] < initial_grid[1], (initial_grid, steps)
    assert steps[3]["pane"] == initial_grid, (initial_grid, steps)
    return dict(initial=initial_grid, steps=log)


def quickselect(app, server):
    log = []
    saved = subprocess.run(["pbpaste"], capture_output=True, text=True).stdout
    try:
        subprocess.run(["pbcopy"], input="before-quickselect", text=True, check=True)
        server.type("clear; echo https://example.com/docs/a1 /usr/local/bin/gft 3f2a9c1e7b4d5f60")
        time.sleep(.8)
        command(app, log, "QuickSelect")
        app.send("text-a")
        time.sleep(.8)
        app.snap("02-after-a")
        log.append(dict(name="a", clipboard=subprocess.run(["pbpaste"], capture_output=True, text=True).stdout))
    finally:
        subprocess.run(["pbcopy"], input=saved, text=True)
    return dict(steps=log)


def panels(app, server):
    log = []
    for name in ("PaneStatus", "ResourceMonitor", "Notifications", "Agents"):
        before = pane(server)
        for run in (1, 2):
            step = command(app, log, name)
            current = pane(server)
            step.update(run=run, columns=current["columns"], rows=current["rows"])
            if name == "ResourceMonitor":
                assert current["columns"] == before["columns"], step
                if run == 1:
                    assert current["rows"] < before["rows"], step
                else:
                    assert current["rows"] == before["rows"], step
    return dict(steps=log)


SCENARIOS = dict(prompts=prompts, font=font, quickselect=quickselect, panels=panels)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--evidence", type=Path, required=True, help="New folder for captures and results")
    parser.add_argument("--gpui", type=Path, default=ROOT / "target/release/graffitty-gpui")
    parser.add_argument("--godot", default="godot", help="Godot executable; runs frontends/godot/project")
    parser.add_argument("--apps", default="godot,gpui")
    parser.add_argument("--scenarios", default=",".join(SCENARIOS))
    args = parser.parse_args()
    evidence = args.evidence.resolve()
    hook, commands = prepare(evidence, args.godot, args.gpui)
    results = {}
    for scenario in args.scenarios.split(","):
        for name in args.apps.split(","):
            for attempt in range(1, 4):
                folder = evidence / scenario / f"{name}-{attempt}"
                try:
                    results[f"{scenario}/{name}"] = dict(session(name, commands[name], hook, folder,
                                                                 SCENARIOS[scenario]), folder=str(folder))
                    break
                except Invalid as error:
                    results[f"{scenario}/{name}/invalid-{attempt}"] = str(error)
            (evidence / "results.json").write_text(json.dumps(results, indent=1))
    print(evidence / "results.json")


if __name__ == "__main__":
    main()
