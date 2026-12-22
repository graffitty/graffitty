"""Replay tab and pane gestures on macOS with a fresh server for each case."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

from checkpoint_server_only import PrivateServer, build_isolated_env

CASES = {
    "split-fit": "Passed split and fit replay.",
    "floating-pane-physics": "Passed per-tab physics menu and palette.",
    "new-pane-physics": "New pane physics replay passed.",
    "transfer-refusal": "Rejected transfer restored the tab, focus and live subscription.",
    "detach-tab": "A dragged tab opened in a separate window with its live terminal.",
    "pane-drop": "Passed GPUI pane-drop regression.",
    "cancel-session-hover": "Canceled session hover restored the source session, tab and pane.",
    "join-session-hover": "Session-hover canvas join moved the original pane into the destination tab.",
}

# The default smoke reaches graph editing after the tab and split gestures.
GRAPH_CHECKS = (
    "Dragging the existing output to a new port and back preserved the waypoint",
    "Deleting the selected waypoint preserved the live wire.",
    "Queue inspector published a 37-message budget",
    "A single wire click opened its queue inspector and Escape returned to graph editing.",
    "Dragging from input to output created the same directed wire.",
    "Graph edit verified from authoritative snapshots",
)

STREAM_CASES = ("chromium-gpu", "chromium-encoded")
STREAM_CHECKS = (
    "Browser fixture verified DOM click position and keyboard input.",
    "Chromium find-in-page verified",
    "Chromium form dropdown verified",
    "Chromium right-click menu verified",
    "Web form editing verified",
    "Chromium page zoom verified",
)

BROWSER_CASES = {
    **dict.fromkeys(STREAM_CASES, "Passed Chromium stream and page input replay."),
    "chromium": "Tab drag changed the authoritative workspace order.",
    "browser-tab-close": "Passed inactive browser tab close and last-tab cancellation.",
    "browser-strip-close": "A touch close held through a drag and released on the next timer while idle.",
}

TOUCH_CASES = {
    "touch-expand": "Touch expand replay passed.",
    "touch-tab-reorder": "Touch tab reorder replay passed.",
    "touch-tab-close": "Touch tab close replay passed.",
    "touch-menu-press": "Touch menu press replay passed.",
    "dock-touch-capture": "Dock touch capture replay passed.",
}


def replay(binary, name, native_key=False):
    with tempfile.TemporaryDirectory(prefix="gft-layout-", dir="/tmp") as folder:
        root = Path(folder)
        env = build_isolated_env(root, Path.home())
        command = [binary, "--smoke-test"]
        if name != "graph":
            command.append(f"--test-{name}")
        if name in TOUCH_CASES:
            env["GRAFFITTY_TOUCH_CONTROLS"] = "1"
            command.append("--touch-controls")
        if name in BROWSER_CASES:
            host = os.environ.get("GRAFFITTY_CHROMIUM_HOST")
            if not host or not Path(host).is_file() or not os.access(host, os.X_OK):
                raise SystemExit("Set GRAFFITTY_CHROMIUM_HOST to the Chromium host executable")
            env["GRAFFITTY_CHROMIUM_HOST"] = str(Path(host).resolve())
            if native_key:
                command.append("--test-chromium-native-key")
            if name == "browser-strip-close":
                env["GRAFFITTY_TOUCH_CONTROLS"] = "1"
                command.append("--touch-controls")
        with PrivateServer(env, root, "/bin/sh", listen="127.0.0.1:0"):
            result = subprocess.run(
                command,
                env=env, capture_output=True, text=True, timeout=80,
            )
        expected = GRAPH_CHECKS if name == "graph" else ((CASES | BROWSER_CASES | TOUCH_CASES)[name],)
        if name == "detach-tab":
            expected += (
                "Escape cleared the drag and preserved workspace, tab order, selection and pane IDs.",
                "The overlapping drop followed the frontmost GPUI window.",
            )
        if name == "chromium":
            expected += GRAPH_CHECKS + (
                "Directional focus verified",
                "Browser Back and Forward shortcuts restored both expected URLs.",
                "Chromium verified: first frame",
                "Close Pane verified",
                "Last Session returned to the original workspace",
                "Dock pointer resize, moving Agents to the right edge, and hide/show verified.",
            )
        if name in STREAM_CASES:
            expected += STREAM_CHECKS
            if native_key:
                expected += ("AppKit sent one K press and one release to the page.",)
            if name == "chromium-encoded":
                expected += (
                    "stream decoded and painted red above blue",
                    "Verified negotiated fallback to",
                    "Verified PNG fallback after encoded codecs were rejected.",
                    "F5 reloaded the active Chromium page.",
                )
        missing = [line for line in expected if line not in result.stdout]
        if result.returncode or missing:
            raise RuntimeError(f"{name} failed ({result.returncode}), missing {missing}\n{result.stdout}\n{result.stderr}")
        print(f"PASS {name}", flush=True)


def _write_result(path: Path, checks: list[str], failures: list[str]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(path.suffix + ".tmp")
    tmp.write_text(json.dumps({"checks": checks, "failures": failures}, indent=2) + "\n", encoding="utf-8")
    tmp.replace(path)


def main():
    if sys.platform != "darwin":
        raise SystemExit("These tab replays use AppKit events and require macOS")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--case", choices=[*CASES, *BROWSER_CASES, *TOUCH_CASES, "graph"], action="append")
    parser.add_argument("--native-key", action="store_true", help="Send AppKit K down/up in a Roman input mode")
    parser.add_argument("--result", type=Path, help="Write structured checks/failures JSON to this path")
    args = parser.parse_args()
    if args.native_key and (not args.case or not set(args.case).issubset(STREAM_CASES)):
        parser.error("--native-key requires chromium-gpu or chromium-encoded cases only")
    binary = os.environ.get("GRAFFITTY_TEST_GPUI", Path(__file__).resolve().parents[2] / "target/release/graffitty-gpui")
    checks, failures = [], []
    for name in args.case or CASES:
        if args.result is None:
            replay(binary, name, args.native_key)
            continue
        try:
            replay(binary, name, args.native_key)
            checks.append(name)
        except (Exception, SystemExit) as error:
            failures.append(f"{name}: {error}")
    if args.result is not None:
        _write_result(args.result, checks, failures)
        if failures:
            raise SystemExit(1)


if __name__ == "__main__":
    main()
