#!/usr/bin/env python3
"""A window resize during Cmd+B, in Main View and zoomed out, at odd window
sizes: the server's Main area changes at most once, to the area the window
settles at. No stale claim (old size or old docks) and no correcting second
claim, counted in the server's own log per case.

Opt-in, on an owned private server with a real window; no live user session
is attached or restarted. Build the Godot extension first.

    GRAFFITTY_TEST_SERVER="$PWD/target/release/gft" uv run tests/godot/test_dock_slide_resize.py --evidence <new dir>

--sizes WxH,WxH sets the two window sizes in output pixels (default
1501x683,1387x611: odd, so a 2x screen lays out half pixels). --plugin picks
the world (default: the fixture's).

Exit 0 pass, 1 fail, 2 cannot judge. Evidence: dock_slide_resize_smoke/
{godot.log, dock-resize.json, server-claims.json}.
"""
import argparse
from contextlib import nullcontext
from datetime import datetime
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

sys.path[:0] = [str(Path(__file__).resolve().parents[2] / d) for d in ("tests/support",)]
from e2e_server import PrivateServer
from e2e_background import prepare_background, background_failures

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = "dock_slide_resize_smoke.gd"
# apps/server/src/lib.rs: one line per workspace_edit with "claim": true.
CLAIM = re.compile(r"^(\S+) \[main-view\] client (\d+) \((\w+)\) claims (\S+)/(\d+) area (\S+): (accepted|refused.*)$")
# A claim's area matches the case's final area within this many logical px.
AREA_PX = 1.0
# Server lines can land just after the case's last frame.
LATE_S = 0.25


def server_claims(log: Path) -> list[dict]:
    claims = []
    for line in log.read_text(errors="replace").splitlines():
        match = CLAIM.match(line)
        if not match:
            continue
        try:
            at = datetime.fromisoformat(match[1]).timestamp()
            area = json.loads(match[6])
        except ValueError:
            continue
        claims.append({"at": at, "client": int(match[2]), "tab": int(match[5]), "area": area,
                       "accepted": match[7] == "accepted"})
    return claims


def same_area(a, b) -> bool:
    return isinstance(a, list) and isinstance(b, list) and len(a) == len(b) == 4 \
        and all(abs(float(x) - float(y)) <= AREA_PX for x, y in zip(a, b))


def judge(cases: list[dict], claims: list[dict]) -> list[str]:
    problems = []
    for case in cases:
        if case.get("skipped") or "t1" not in case:
            continue
        inside = [c for c in claims if case["t0"] <= c["at"] <= case["t1"] + LATE_S]
        case["server_claims"] = inside
        accepted = [c for c in inside if c["accepted"]]
        if len(accepted) > 1:
            problems.append(f"{case['case']}: {len(accepted)} accepted claims (duplicate): {[c['area'] for c in accepted]}")
        stale = [c for c in accepted if not same_area(c["area"], case.get("final_area"))]
        if stale:
            problems.append(f"{case['case']}: claimed {[c['area'] for c in stale]}, landed at {case.get('final_area')} (stale)")
        print(f"{case['case']}: server log {len(inside)} claims ({len(accepted)} accepted), final area {case.get('final_area')}")
    return problems


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--evidence", type=Path)
    parser.add_argument("--sizes", help="two window sizes, WxH,WxH (default 1501x683,1387x611)")
    parser.add_argument("--plugin", help="world to attach with (default: the fixture's)")
    args = parser.parse_args()
    if args.evidence:
        args.evidence.mkdir(parents=True, exist_ok=False)
    # macOS's default temporary path can exceed Unix socket path limits.
    folder = nullcontext(args.evidence) if args.evidence else tempfile.TemporaryDirectory(prefix="gfx-", dir="/tmp" if os.name != "nt" else None)
    with folder as temporary:
        directory = Path(temporary)
        env = {k: v for k, v in os.environ.items() if not k.startswith(("GRAFFITTY_", "GFT_", "CODEX_"))}
        env["GRAFFITTY_EFFECT_FIXTURE"] = "1"
        if args.sizes:
            env["DOCK_RESIZE_SIZES"] = args.sizes
        if args.plugin:
            env["DOCK_RESIZE_PLUGIN"] = args.plugin
        for kind in ("CONFIG", "STATE", "CACHE", "DATA"):
            env[f"XDG_{kind}_HOME"] = str(directory / kind.lower())
        with PrivateServer(env, directory, "pwsh.exe" if os.name == "nt" else "/bin/sh") as owner:
            subprocess.run([str(owner.binary), "session", "new", "-d", "-s", "alpha"], env=env, check=True, timeout=20)
            evidence = directory / Path(SCRIPT).stem
            evidence.mkdir()
            env["GRAFFITTY_TEST_EVIDENCE"] = str(evidence)
            graphics = prepare_background(env, evidence / "guard") if sys.platform == "darwin" else []
            with (evidence / "godot.log").open("w") as log:
                result = subprocess.run([os.environ.get("GODOT", "godot"), *graphics,
                                         "--path", str(ROOT / "frontends/godot/project"),
                                         "--script", "tests/" + SCRIPT],
                                        env=env, stdout=log, stderr=subprocess.STDOUT, timeout=240)
            output = (evidence / "godot.log").read_text()
            print(output)
            if graphics and background_failures(evidence / "guard"):
                print(f"INVALID background guard: {background_failures(evidence / 'guard')}")
                raise SystemExit(2)
            record = evidence / "dock-resize.json"
            cases = json.loads(record.read_text()) if record.exists() else []
            problems = judge(cases, server_claims(owner.directory / "server.log"))
            (evidence / "server-claims.json").write_text(json.dumps(cases, indent=2))
            for problem in problems:
                print("FAIL " + problem)
            if result.returncode == 2 and not problems:
                print(f"INVALID cannot judge; see {evidence}")
                raise SystemExit(2)
            if result.returncode != 0 or problems or "ERROR:" in output:
                print(f"FAIL see {evidence}")
                raise SystemExit(1)
            print(f"PASS resize during Cmd+B; evidence {evidence}")


if __name__ == "__main__":
    main()
