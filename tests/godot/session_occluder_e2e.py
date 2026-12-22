#!/usr/bin/env python3
"""Session switch past a foreground occluder in Bistro, on an isolated owner."""
import argparse
import os
from pathlib import Path
import subprocess
import sys
ROOT = Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT / "tests/support")]
from e2e_server import PrivateServer
from e2e_background import prepare_background, background_failures
from e2e_bistro import installed_bistro, link_bistro


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--evidence", type=Path, required=True)
    parser.add_argument("--godot", default=os.environ.get("GRAFFITTY_TEST_GODOT", "godot"))
    parser.add_argument("--headful", action="store_true", help="Show the window (required on Windows)")
    args = parser.parse_args()
    directory = args.evidence.resolve()
    bistro = installed_bistro()
    directory.mkdir(parents=True, exist_ok=False)
    env = {k: v for k, v in os.environ.items() if not k.startswith(("GRAFFITTY_",))}
    for kind in ("CONFIG", "STATE", "DATA", "CACHE"):
        env[f"XDG_{kind}_HOME"] = str(directory / kind.lower())
    link_bistro(directory / "data", bistro)
    shell = "pwsh.exe" if os.name == "nt" else "/bin/sh"
    if os.name == "nt" and not args.headful:
        parser.error("Windows rendering requires --headful")
    env["OCCLUDER_EVIDENCE"] = str(directory)
    with PrivateServer(env, directory, shell) as server:
        # The client attaches to alpha; the smoke switches to beta and back.
        for name in ("alpha", "beta"):
            subprocess.run([str(server.binary), "session", "new", "-d", "-s", name], env=env, capture_output=True, check=True)
        flags = [] if args.headful else prepare_background(env, directory / "gpu")
        with (directory / "godot.log").open("w") as log:
            result = subprocess.run([args.godot, "--path", str(ROOT / "frontends/godot/project"),
                *flags, "--script", "res://tests/session_occluder_smoke.gd", "--",
                "--no-plugin", "--shell=" + shell], env=env, stdout=log, stderr=subprocess.STDOUT, timeout=240)
        text = (directory / "godot.log").read_text(encoding="utf-8")
        assert result.returncode == 0 and "SESSION_OCCLUDER_PASS" in text and "FAIL " not in text, text
        assert "SCRIPT ERROR:" not in text, text
        if not args.headful:
            assert not background_failures(directory / "gpu"), "Background rendering guard failed"
    print("SESSION_OCCLUDER_E2E_PASS", directory)


if __name__ == "__main__":
    main()
