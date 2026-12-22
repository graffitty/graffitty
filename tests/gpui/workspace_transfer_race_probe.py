#!/usr/bin/env python3
"""Another client moves the pane GPUI shows: stale requests must not reach it.

    python3 tests/gpui/workspace_transfer_race_probe.py --evidence <new dir> [--rounds 3] [--expect any]

Opt-in second mode of `workspace_repeat_probe.py` (bench:
`workspace/workspace_transfer_race.rs`). Two real private clients:
- the source client, attached to Alpha with GPUI, adds a spare tab and then
  moves the tab of GPUI's focused pane to a new session;
- the destination client attaches to that new session.

GPUI waits at a bounded barrier on its main thread, so it cannot poll the
new topology. It then drives the moved pane through the normal user paths:
keys, paste, theme, asset flush.

Always fails on:
- terminal input from GPUI in the moved pane (`racestaleNN`, `racepastestaleNN`);
- a round that did not arm (GPUI already knew about the move);
- a missing positive control: `movedNN` from the destination client in the
  moved pane, or `raceokNN` from GPUI in the pane it focuses next;
- a rejection for a pane the probe did not move.

Counts, kept apart:
- recorded: `Workspace rejection:` lines in the server log for the moved
  pane (every stale request the server refused);
- shown: "Session is not in this workspace" entries in GPUI's Messages
  panel (what the user saw). Identical errors within 2 s share one entry.

Both modes require the server to reject the stale sends. Use
`--expect reproduced` for a visible error and `--expect clean` for none.

Needs a macOS GPUI release build with `--features terminal-bench`, and `gft`.
"""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import screen_checks as checks
from workspace_repeat_probe import has_line, history

SESSION = "Alpha"
REJECTION = re.compile(r"^(?:\S+ )?Workspace rejection: request=(\S+) method=(\S+) sequence=(\S+) target=(\S+) workspace=(\S+)")
RESULT = "workspace-transfer-race.json"
BARRIER = 60


def sync(client):
    """The server's current topology for this client's session."""
    client.sequence += 1
    request = client.sequence
    client.send(dict(type="sync", request=request))
    while True:
        message = client.until(lambda m: m.get("type") == "topology" or m.get("request") == request)
        if message.get("request") == request:
            return client.topology


def publish(path, value):
    partial = path.with_name(path.name + ".partial")
    partial.write_text(json.dumps(value))
    partial.rename(path)


def wait_file(path, app):
    deadline = time.monotonic() + BARRIER
    while not path.is_file():
        if app.poll() is not None:
            raise RuntimeError(f"app exited ({app.returncode}) before {path.name}")
        if time.monotonic() > deadline:
            raise RuntimeError(f"no {path.name} after {BARRIER} s")
        time.sleep(0.005)
    return json.loads(path.read_text())


def move_round(round, folder, app, local, source, destinations):
    """One barrier: move GPUI's focused pane away, then release GPUI."""
    ready = wait_file(folder / f"transfer-race-ready-{round:02}.json", app)
    pane = ready["pane"]
    tab = next(p["tab"] for p in sync(source)["panes"] if p["id"] == pane)
    # A spare tab first, so the session never empties.
    spare = source.action("create", kind="tab")
    if spare.get("type") == "error":
        raise RuntimeError(f"round {round}: create failed: {spare}")
    moved = source.action("session_transfer", tab=tab)
    if moved.get("type") == "error":
        raise RuntimeError(f"round {round}: transfer failed: {moved}")
    destination = moved["workspace"]
    viewer = checks.PrivateClient(local, destination, timeout=30)
    destinations.append((round, destination, pane, viewer))
    landed = pane in {p["id"] for p in viewer.topology["panes"]}
    publish(folder / f"transfer-race-go-{round:02}.json",
            dict(round=round, moved=pane, tab=tab, destination=destination, spare=spare["created"]))
    # Positive control: the destination's own client can type into it.
    typed = viewer.action("text", pane, text=f"echo moved{round:02}\n")
    return dict(round=round, pane=pane, destination=destination, landed=landed, typed=typed.get("type"))


def pane_history(texts, pane):
    # The next round can move the previous round's positive control.
    return next((panes[pane] for panes in texts.values() if pane in panes), "")


def run(binary, folder, rounds, world):
    folder.mkdir(parents=True, exist_ok=False)
    env = checks.isolated_env(folder)
    with (folder / "config/graffitty/client.toml").open("a") as config:
        config.write('cursor_blink="off"\n')
    env["GRAFFITTY_TEST_WORKSPACE_REJECTION"] = "1"
    moves, destinations, texts = [], [], {}
    with checks.PrivateServer(env, folder, "/bin/sh") as private:
        local = json.loads(private.descriptor.read_text())["local"]
        source = checks.PrivateClient(local, SESSION, timeout=30)
        app_env = dict(env, GRAFFITTY_TEST_WORKSPACE_REPEAT=str(rounds), GRAFFITTY_TEST_WORKSPACE_REPEAT_MODE="transfer",
                       GRAFFITTY_TEST_GRID_DIR=str(folder))
        try:
            with (folder / "app.log").open("w") as log:
                app = subprocess.Popen([str(binary), f"--workspace={SESSION}", f"--plugin={world}", "--bench-workspace",
                                        f"--session-connection={private.descriptor}"],
                                       env=app_env, stdout=log, stderr=subprocess.STDOUT)
                try:
                    for round in range(rounds):
                        moves.append(move_round(round, folder, app, local, source, destinations))
                    code = app.wait(timeout=120)
                except BaseException:
                    app.kill()
                    app.wait()
                    raise
            result = folder / RESULT
            records = json.loads(result.read_text())["rounds"] if result.is_file() else []
            # Command output can trail the app's exit.
            deadline = time.monotonic() + 10
            while True:
                texts = {SESSION: {p["id"]: history(source, p["id"]) for p in sync(source)["panes"]}}
                for round, destination, pane, viewer in destinations:
                    texts[destination] = {p["id"]: history(viewer, p["id"]) for p in sync(viewer)["panes"]}
                if time.monotonic() > deadline or all(
                        has_line(pane_history(texts, r["arrived"]), r["ok"].removeprefix("echo ")) for r in records):
                    break
                time.sleep(0.2)
        finally:
            for client in [source] + [d[3] for d in destinations]:
                client.socket.close()
        (folder / "histories.json").write_text(json.dumps(
            {session: {str(p): text for p, text in panes.items()} for session, panes in texts.items()}, indent=2))
        server_log = private.directory / "server.log"
        server = server_log.read_text(errors="replace") if server_log.is_file() else ""
    return code, moves, records, texts, server


def verify(folder, code, moves, records, texts, server, rounds, expect):
    failures = []
    log = (folder / "app.log").read_text(errors="replace")
    if code != 0 or "panicked" in log:
        failures.append(f"app exit {code}; see {folder / 'app.log'}")
    if len(records) != rounds or len(moves) != rounds:
        failures.append(f"{len(records)} of {rounds} rounds recorded, {len(moves)} moved")
    rejected = [m.groups() for m in map(REJECTION.match, server.splitlines()) if m]
    moved = {m["pane"] for m in moves}
    for kind, method, sequence, target, workspace in rejected:
        if not target.isdigit() or int(target) not in moved:
            failures.append(f"rejection for a pane the probe did not move: {kind} target={target} workspace={workspace}")
    rows = []
    for r, m in zip(records, moves):
        label, pane = f"round {r['round']}", r["moved"]
        if pane != m["pane"] or r["destination"] != m["destination"]:
            failures.append(f"{label}: GPUI and the probe disagree on the moved pane")
        if not (r["armed"] and r["focused"]):
            failures.append(f"{label}: not armed (GPUI could target t{pane}: {r['armed']}, focused: {r['focused']})")
        if not m["landed"] or m["typed"] != "ack":
            failures.append(f"{label}: t{pane} did not land in {m['destination']} or refused its own client")
        moved_text = texts.get(m["destination"], {}).get(pane, "")
        if not has_line(moved_text, f"moved{r['round']:02}"):
            failures.append(f"{label}: destination client's moved{r['round']:02} missing from t{pane}")
        ok = r["ok"].removeprefix("echo ")
        if not has_line(pane_history(texts, r["arrived"]), ok):
            failures.append(f"{label}: {ok!r} missing from t{r['arrived']}")
        recorded = [x for x in rejected if x[3] == str(pane)]
        shown = r["shown_after"] - r["shown_before"]
        kinds = sorted({x[0].strip('"') for x in recorded})
        rows.append(f"{label}: t{pane} -> {m['destination']} recorded {len(recorded)} {kinds} "
                    f"shown +{shown} theme_sent={r['theme_sent']}")
        if expect != "any":
            expected = {"input", "paste"}
            if r["theme_sent"]:
                expected.add("terminal_theme")
            if missing := expected.difference(kinds):
                failures.append(f"{label}: no rejection recorded for {sorted(missing)}")
    for session, panes in texts.items():
        for pane, text in panes.items():
            for stale in sorted(set(re.findall(r"race(?:paste)?stale\d\d", text))):
                failures.append(f"{stale!r} reached t{pane} in {session}")
    shown_total = json.loads((folder / RESULT).read_text())["shown_total"] if (folder / RESULT).is_file() else 0
    if expect == "reproduced" and not shown_total:
        failures.append("expected at least one visible rejection")
    if expect == "clean" and shown_total:
        failures.append(f"expected clean: {len(rejected)} recorded, {shown_total} shown")
    for row in rows:
        print(row)
    print(f"RECORDED {len(rejected)} (server log)  SHOWN {shown_total} (Messages panel)")
    for failure in failures:
        print(f"FAIL {failure}")
    print("PASS" if not failures else f"FAILED {len(failures)}", folder)
    return 0 if not failures else 1


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--gpui", type=Path, default=checks.ROOT / "target/release/graffitty-gpui")
    parser.add_argument("--evidence", type=Path, required=True)
    parser.add_argument("--rounds", type=int, default=3, help="1..30")
    parser.add_argument("--world", choices=("flat-2d", "flat-3d"), default="flat-2d")
    parser.add_argument("--expect", choices=("any", "reproduced", "clean"), default="any")
    args = parser.parse_args()
    if not 1 <= args.rounds <= 30:
        parser.error("--rounds must be 1..30")
    os.environ.setdefault("GRAFFITTY_TEST_SERVER", str(checks.ROOT / "target/release/gft"))
    folder = args.evidence.resolve()
    code, moves, records, texts, server = run(args.gpui.resolve(), folder, args.rounds, args.world)
    raise SystemExit(verify(folder, code, moves, records, texts, server, args.rounds, args.expect))


if __name__ == "__main__":
    main()
