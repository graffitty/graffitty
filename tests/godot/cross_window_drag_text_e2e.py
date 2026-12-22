#!/usr/bin/env python3
"""Cross-window pane drag (TerminalApplication's LivePaneDrag path) on a private owner.

Window 1 attaches to alpha; the app opens window 2 on a new session. A pane
with painted text is dragged from window 1 over window 2 and dropped, then
window 2 switches sessions away and back. Its text must stay drawn. Mirrors
tests/godot/test_session_effects.py --case drag-text (cmd.exe fixture shell
on Windows: a pwsh.exe fixture shell does not receive client input here).
"""
import argparse
import os
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT / "tests/support")]
from e2e_server import PrivateServer


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--evidence", type=Path, required=True)
    parser.add_argument("--godot", default=os.environ.get("GODOT", "godot"))
    parser.add_argument("--shell", default="cmd.exe" if os.name == "nt" else "/bin/sh")
    args = parser.parse_args()
    directory = args.evidence.resolve()
    directory.mkdir(parents=True, exist_ok=False)
    env = {k: v for k, v in os.environ.items() if not k.startswith(("GRAFFITTY_", "GFT_", "CODEX_"))}
    env["GRAFFITTY_EFFECT_FIXTURE"] = "1"
    for kind in ("CONFIG", "STATE", "CACHE", "DATA"):
        env[f"XDG_{kind}_HOME"] = str(directory / kind.lower())
    with PrivateServer(env, directory, args.shell) as owner:
        for name in ("alpha", "beta"):
            subprocess.run([str(owner.binary), "session", "new", "-d", "-s", name, "-c", str(directory)],
                           env=env, check=True, timeout=20)
        evidence = directory / "cross_window_drag_text_smoke"
        evidence.mkdir()
        env["GRAFFITTY_TEST_EVIDENCE"] = str(evidence)
        env["GRAFFITTY_TITLE_TEXT_SHELL"] = Path(args.shell).stem.lower()
        with (evidence / "godot.log").open("w") as log:
            result = subprocess.run([args.godot, "--path", str(ROOT / "frontends/godot/project"),
                                     "--script", "tests/cross_window_drag_text_smoke.gd"],
                                    env=env, stdout=log, stderr=subprocess.STDOUT, timeout=240)
        output = (evidence / "godot.log").read_text(encoding="utf-8", errors="replace")
        for line in output.splitlines():
            if line.startswith(("PASS", "FAIL", "CROSS", "Fixture", "SCRIPT ERROR")):
                print(line)
        print("exit", result.returncode, evidence)


if __name__ == "__main__":
    main()
