#!/usr/bin/env python3
"""Move tabs and panes between two windows on an isolated owner.

The smoke samples each window's connection errors while both windows idle
after every move, and proves the capture with a deliberate stale-window
request that must be refused as "Session is not in this workspace".
The private server also records each workspace rejection.
"""
import argparse
import collections
import os
from pathlib import Path
import re
import subprocess
import sys
ROOT = Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT / "tests/support")]
from e2e_server import PrivateServer


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--evidence", type=Path, required=True)
    parser.add_argument("--godot", default=os.environ.get("GRAFFITTY_TEST_GODOT", "godot"))
    parser.add_argument("--headful", action="store_true", help="Show the windows (required on Windows)")
    args = parser.parse_args()
    if os.name == "nt" and not args.headful:
        parser.error("Windows rendering requires --headful")
    directory = args.evidence.resolve()
    directory.mkdir(parents=True, exist_ok=False)
    env = {k: v for k, v in os.environ.items() if not k.startswith(("GRAFFITTY_",))}
    for kind in ("CONFIG", "STATE", "DATA", "CACHE"):
        env[f"XDG_{kind}_HOME"] = str(directory / kind.lower())
    env["GRAFFITTY_TEST_WORKSPACE_REJECTION"] = "1"
    shell = "pwsh.exe" if os.name == "nt" else "/bin/sh"
    with PrivateServer(env, directory, shell) as server:
        with (directory / "godot.log").open("w") as log:
            result = subprocess.run([args.godot, "--path", str(ROOT / "frontends/godot/project"),
                "--script", "res://tests/session_workspace_repeat_smoke.gd", "--",
                "--no-plugin", "--shell=" + shell], env=env, stdout=log, stderr=subprocess.STDOUT, timeout=240)
        server_log = server.directory / "server.log"
    text = (directory / "godot.log").read_text(encoding="utf-8", errors="replace")
    rejections = []
    for log in {path.resolve() for path in [server_log, *directory.rglob("server.log")]}:
        if log.is_file():
            rejections += [line for line in log.read_text(encoding="utf-8", errors="replace").splitlines()
                           if line.startswith("Workspace rejection:")]
    kinds = collections.Counter(re.sub(r"sequence=\S+ ", "", line) for line in rejections)
    print("REJECTIONS", len(rejections))
    for line, count in kinds.most_common(20):
        print(count, line)
    for line in text.splitlines():
        if line.startswith(("REPEAT", "PASS", "FAIL", "SCRIPT ERROR", "SESSION_WORKSPACE")):
            print(line)
    print("exit", result.returncode, directory)
    assert result.returncode == 0 and "SESSION_WORKSPACE_REPEAT_DONE" in text, directory
    assert "SCRIPT ERROR:" not in text and "FAIL " not in text, directory


if __name__ == "__main__":
    main()
