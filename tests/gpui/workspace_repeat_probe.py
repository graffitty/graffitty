#!/usr/bin/env python3
"""Repeated session switches must never send stale pane requests.

    python3 tests/gpui/workspace_repeat_probe.py --evidence <new dir> [--rounds 9]

Runs `frontends/gpui/src/terminal_bench/workspace/workspace_repeat.rs` on
a private server with `GRAFFITTY_TEST_WORKSPACE_REJECTION=1`. Each round
sends a real session switch. With no await in between, it then types,
pastes and changes the theme against the pane being left. Every third round
switches away and straight back.

PASS needs all of:
- no `Workspace rejection:` line in the server log, and no
  "Session is not in this workspace" in the app log;
- every round arrived on its expected session with the theme change held;
- each round's `echo okNN` output is in the arrived pane's history (the
  positive control: the switch happened and the new pane takes input);
- no `stale` marker (typed or pasted) in any pane.

Needs a macOS GPUI build with `--features terminal-bench` (release, per
AGENTS.md) and `gft`.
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

FIRST, PEER = "Alpha", "Beta"
REJECTION = "Workspace rejection:"
FORBIDDEN = "Session is not in this workspace"


def history(client, pane):
    """The pane's text as the server keeps it."""
    client.sequence += 1
    request = client.sequence
    client.send(dict(type="history", session=pane, request=request))
    message = client.until(lambda m: (m.get("type") == "history" and m.get("session") == pane)
                           or m.get("request") == request)
    if message.get("type") != "history":
        raise RuntimeError(f"history failed for t{pane}: {message}")
    client.until(lambda m: m.get("request") == request)
    return message["text"]


def histories(local, sessions):
    """{session ID: {pane ID: text}} for the bench's [first, peer] session IDs."""
    texts = {}
    for name, session in zip((FIRST, PEER), sessions):
        client = checks.PrivateClient(local, name, timeout=30)
        try:
            texts[session] = {p["id"]: history(client, p["id"]) for p in client.topology["panes"]}
        finally:
            client.socket.close()
    return texts


def run(binary, folder, rounds, world):
    folder.mkdir(parents=True, exist_ok=False)
    env = checks.isolated_env(folder)
    with (folder / "config/graffitty/client.toml").open("a") as config:
        config.write('cursor_blink="off"\n')
    # The server inherits this and logs every workspace rejection.
    env["GRAFFITTY_TEST_WORKSPACE_REJECTION"] = "1"
    with checks.PrivateServer(env, folder, "/bin/sh") as private:
        local = json.loads(private.descriptor.read_text())["local"]
        # Both sessions exist, each with a shell, before the app attaches.
        for name in (FIRST, PEER):
            checks.PrivateClient(local, name, timeout=30).socket.close()
        app_env = dict(env, GRAFFITTY_TEST_WORKSPACE_REPEAT=str(rounds),
                       GRAFFITTY_TEST_WORKSPACE_REPEAT_PEER=PEER, GRAFFITTY_TEST_GRID_DIR=str(folder))
        with (folder / "app.log").open("w") as log:
            app = subprocess.run([str(binary), f"--workspace={FIRST}", f"--plugin={world}", "--bench-workspace",
                                  f"--session-connection={private.descriptor}"],
                                 env=app_env, timeout=300, stdout=log, stderr=subprocess.STDOUT, check=False)
        # The last round's command output can trail the app's exit.
        result = folder / "workspace-repeat.json"
        written = json.loads(result.read_text()) if result.is_file() else {}
        records, sessions = written.get("rounds", []), written.get("sessions", [])
        names = dict(zip(sessions, (FIRST, PEER)))
        texts = {}
        deadline = time.monotonic() + 10
        while len(sessions) == 2:
            texts = histories(local, sessions)
            if time.monotonic() > deadline or all(
                    has_line(texts.get(r["to"], {}).get(r["pane"], ""), r["ok"].removeprefix("echo "))
                    for r in records):
                break
            time.sleep(0.2)
        (folder / "histories.json").write_text(json.dumps({"names": names, "texts": {
            session: {str(pane): text for pane, text in panes.items()} for session, panes in texts.items()}}, indent=2))
        server_log = private.directory / "server.log"
    return app.returncode, records, texts, names, server_log


def has_line(text, line):
    return any(row.strip() == line for row in text.splitlines())


def verify(folder, code, records, texts, names, server_log, rounds):
    failures = []
    log = (folder / "app.log").read_text(errors="replace")
    server = server_log.read_text(errors="replace") if server_log.is_file() else ""
    rejections = [row for row in server.splitlines() if row.startswith(REJECTION)]
    if code != 0 or "panicked" in log:
        failures.append(f"app exit {code}; see {folder / 'app.log'}")
    for row in rejections[:20]:
        failures.append(row)
    if FORBIDDEN in log:
        failures.append(f"app log reports {FORBIDDEN!r}")
    if len(records) != rounds:
        failures.append(f"{len(records)} of {rounds} rounds recorded")
    current = None
    for r in records:
        label = f"round {r['round']}"
        current = current or r["from"]
        if r["from"] != current:
            failures.append(f"{label}: started on {r['from']}, expected {current}")
        expected = r["from"] if r["bounce"] else r["away"]
        if r["to"] != expected or r["away"] == r["from"]:
            failures.append(f"{label}: arrived on {r['to']}, expected {expected}")
        if not r["theme_held"]:
            failures.append(f"{label}: the theme change was not held")
        if not r["bounce"] and r["old_pane"] in r["panes"]:
            failures.append(f"{label}: old pane t{r['old_pane']} still shows")
        ok = r["ok"].removeprefix("echo ")
        if not has_line(texts.get(r["to"], {}).get(r["pane"], ""), ok):
            failures.append(f"{label}: {ok!r} missing from t{r['pane']} in {names.get(r['to'], r['to'])}")
        current = r["to"]
    for session, panes in texts.items():
        for pane, text in panes.items():
            for stale in sorted(set(re.findall(r"stale\d+", text))):
                failures.append(f"{stale!r} reached t{pane} in {names.get(session, session)}")
    print(f"ROUNDS {len(records)}/{rounds} REJECTIONS {len(rejections)}")
    for failure in failures:
        print(f"FAIL {failure}")
    print("PASS" if not failures else f"FAILED {len(failures)}", folder)
    return 0 if not failures else 1


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--gpui", type=Path, default=checks.ROOT / "target/release/graffitty-gpui")
    parser.add_argument("--evidence", type=Path, required=True)
    parser.add_argument("--rounds", type=int, default=9, help="1..30; every third round bounces")
    parser.add_argument("--world", choices=("flat-2d", "flat-3d"), default="flat-2d")
    args = parser.parse_args()
    if not 1 <= args.rounds <= 30:
        parser.error("--rounds must be 1..30")
    os.environ.setdefault("GRAFFITTY_TEST_SERVER", str(checks.ROOT / "target/release/gft"))
    folder = args.evidence.resolve()
    code, records, texts, names, server_log = run(args.gpui.resolve(), folder, args.rounds, args.world)
    raise SystemExit(verify(folder, code, records, texts, names, server_log, args.rounds))


if __name__ == "__main__":
    main()
