"""Two production Windows launches separated by natural owner shutdown.

Runs `graffitty-gpui.exe` without `--isolated`, exercising the real connect-or-start
path, isolated `GRAFFITTY_SERVER_DESCRIPTOR`, single usable PowerShell/cmd
shell, voluntary exit on `exit\\r`, natural owner shutdown with descriptor
removal, absence of reconnect-loop restart over 5 seconds, and fresh owner and
shell `(pid, birth)` identities on the second launch.
"""
from __future__ import annotations

import argparse
import ctypes
import hashlib
import json
import os
import subprocess
import sys
import tempfile
import time
from ctypes import wintypes
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
sys.path[:0] = [
    str(ROOT / "tests/gpui"),
    str(ROOT / "tests/platform/windows"),
    str(ROOT / "tests/server"),
    str(ROOT / "tests/support"),
]

from test_session_transfer import Peer, _wait_history
from windows_desktop import (
    build_isolated_env,
    kill_owned_pid_tree,
    prepare_short_temp_dir,
    require_interactive_windows_session,
    resolve_binary,
    scrub_token_files,
)

STARTUP_ERROR_MARKERS = (
    "Cannot connect to Graffitty session server:",
    "Configuration error:",
)


class ProcessHandle:
    """Keep the original process identity through exit; never probe with kill(0)."""
    def __init__(self, pid):
        self.pid = pid
        self.api = ctypes.WinDLL("kernel32", use_last_error=True)
        self.api.OpenProcess.argtypes = [wintypes.DWORD, wintypes.BOOL, wintypes.DWORD]
        self.api.OpenProcess.restype = wintypes.HANDLE
        self.api.WaitForSingleObject.argtypes = [wintypes.HANDLE, wintypes.DWORD]
        self.api.GetProcessTimes.argtypes = [wintypes.HANDLE] + [ctypes.POINTER(wintypes.FILETIME)] * 4
        self.api.GetExitCodeProcess.argtypes = [wintypes.HANDLE, ctypes.POINTER(wintypes.DWORD)]
        self.api.TerminateProcess.argtypes = [wintypes.HANDLE, wintypes.UINT]
        self.api.CloseHandle.argtypes = [wintypes.HANDLE]
        self.handle = self.api.OpenProcess(0x100000 | 0x1000 | 1, False, pid)
        if not self.handle:
            raise ctypes.WinError(ctypes.get_last_error())
        times = [wintypes.FILETIME() for _ in range(4)]
        if not self.api.GetProcessTimes(self.handle, *(ctypes.byref(value) for value in times)):
            self.api.CloseHandle(self.handle)
            raise ctypes.WinError(ctypes.get_last_error())
        self.birth = (times[0].dwHighDateTime << 32) | times[0].dwLowDateTime

    def exited(self, timeout_ms=0):
        result = self.api.WaitForSingleObject(self.handle, timeout_ms)
        if result not in (0, 258):
            raise ctypes.WinError(ctypes.get_last_error())
        return result == 0

    def cleanup(self):
        if not self.exited():
            self.api.TerminateProcess(self.handle, 1)
            self.exited(5000)
        self.api.CloseHandle(self.handle)


def _shell_command(shell: str, cycle: int) -> tuple[str, str]:
    marker = f"RELAUNCH_READY_{cycle}"
    if shell == "cmd.exe":
        return marker, f"echo RELAUNCH_^READY_{cycle}\r"
    return marker, f"Write-Output ('RELAUNCH_' + 'READY_{cycle}')\r"


def _list_sessions(binary: Path, env: dict[str, str]) -> list[dict[str, object]]:
    result = subprocess.run(
        [str(binary), "session", "list", "--json"],
        env=env,
        capture_output=True,
        text=True,
        encoding="utf-8",
        timeout=10,
        check=False,
    )
    if result.returncode != 0 or not result.stdout.strip():
        return []
    parsed = json.loads(result.stdout)
    return parsed if isinstance(parsed, list) else []


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--evidence", type=Path, required=True)
    parser.add_argument("--server", type=Path, help="Explicit gft.exe path (or GRAFFITTY_TEST_SERVER).")
    parser.add_argument("--gpui", type=Path, help="Explicit graffitty-gpui.exe path (or GRAFFITTY_TEST_GPUI).")
    parser.add_argument(
        "--shell",
        choices=("pwsh.exe", "powershell.exe", "cmd.exe"),
        default="pwsh.exe",
    )
    args = parser.parse_args(argv)

    try:
        session_info = require_interactive_windows_session()
        server_bin = resolve_binary(args.server, "GRAFFITTY_TEST_SERVER", "server (gft.exe)")
        gpui_bin = resolve_binary(args.gpui, "GRAFFITTY_TEST_GPUI", "GPUI (graffitty-gpui.exe)")
    except Exception as error:
        print(f"[windows_gpui_relaunch_e2e] {error}", file=sys.stderr)
        return 2

    directory = args.evidence.resolve()
    directory.mkdir(parents=True, exist_ok=False)
    temp_dir, short_temp_ctx = prepare_short_temp_dir(directory)
    # Windows AF_UNIX holder sockets share the descriptor's directory.
    runtime = tempfile.TemporaryDirectory(prefix="gft-win-")
    descriptor = Path(runtime.name) / "server.json"
    env = build_isolated_env(directory, temp_dir, server_bin, gpui_bin)
    env["GRAFFITTY_SERVER_DESCRIPTOR"] = str(descriptor)

    config_dir = Path(env["XDG_CONFIG_HOME"]) / "graffitty"
    config_dir.mkdir(parents=True, exist_ok=True)
    shell_argv = [args.shell] if args.shell == "cmd.exe" else [args.shell, "-NoLogo", "-NoProfile"]
    (config_dir / "server.toml").write_text(
        "[terminal]\nshell = " + json.dumps(shell_argv) + "\nshell_integration = true\n",
        encoding="utf-8",
    )

    report: dict[str, object] = {
        "shell": args.shell,
        "session": session_info,
        "cli_sha256": hashlib.sha256(server_bin.read_bytes()).hexdigest(),
        "gpui_sha256": hashlib.sha256(gpui_bin.read_bytes()).hexdigest(),
        "cycles": [],
    }

    try:
        for cycle in (1, 2):
            output = directory / str(cycle)
            output.mkdir()
            assert not descriptor.exists(), "No stale descriptor may remain before a normal launch"
            gpui_log = output / "gpui.log"
            app_log = output / "gpui-app.log"
            watched: list[ProcessHandle] = []
            peer: Peer | None = None
            owner: ProcessHandle | None = None
            frontend: subprocess.Popen[bytes] | None = None

            with gpui_log.open("wb") as log_file:
                frontend = subprocess.Popen(
                    [str(gpui_bin), "--no-plugin", "--log-file", str(app_log)],
                    env=env,
                    cwd=str(output),
                    stdin=subprocess.DEVNULL,
                    stdout=log_file,
                    stderr=subprocess.STDOUT,
                    creationflags=getattr(subprocess, "CREATE_NEW_PROCESS_GROUP", 0),
                )
                try:
                    deadline = time.monotonic() + 35.0
                    identity: dict[str, object] | None = None
                    while identity is None:
                        assert frontend.poll() is None, "GPUI exited before starting its local server"
                        assert time.monotonic() < deadline, "Normal GPUI startup timed out waiting for server.json"
                        if descriptor.exists():
                            try:
                                parsed = json.loads(descriptor.read_text(encoding="utf-8"))
                            except (OSError, json.JSONDecodeError):
                                parsed = None
                            if isinstance(parsed, dict) and parsed.get("pid") and parsed.get("local"):
                                identity = parsed
                                owner = ProcessHandle(int(parsed["pid"]))
                                watched.append(owner)
                                break
                        time.sleep(0.05)

                    assert owner is not None and identity is not None
                    sessions: list[dict[str, object]] = []
                    while not sessions:
                        assert frontend.poll() is None, "GPUI exited before initial session became ready"
                        assert time.monotonic() < deadline, "Timed out waiting for initial GPUI session"
                        sessions = _list_sessions(server_bin, env)
                        if not sessions:
                            time.sleep(0.05)
                    assert len(sessions) == 1, f"Fresh launch must create exactly one session: {sessions}"

                    workspace = str(sessions[0]["id"])
                    peer = Peer(identity["local"], workspace=workspace, new=False, fallback=False, timeout=10)
                    panes = peer.sync().get("panes", [])
                    while not panes:
                        assert frontend.poll() is None, "GPUI exited before initial pane became ready"
                        assert time.monotonic() < deadline, "Timed out waiting for initial pane"
                        time.sleep(0.05)
                        panes = peer.sync().get("panes", [])
                    assert len(panes) == 1, f"Fresh launch must have exactly one usable shell: {panes}"

                    pane = panes[0]
                    pane_id = int(pane["id"])
                    shell = ProcessHandle(int(pane["pid"]))
                    watched.append(shell)
                    assert not owner.exited() and not shell.exited()

                    marker, command = _shell_command(args.shell, cycle)
                    assert peer.action("text", pane_id, text=command)["type"] == "ack"
                    _wait_history(peer, pane_id, marker, timeout=15.0)

                    cycles = report["cycles"]
                    assert isinstance(cycles, list)
                    if cycles:
                        previous = cycles[-1]
                        assert (owner.pid, owner.birth) != (previous["server_pid"], previous["server_birth"])
                        assert (shell.pid, shell.birth) != (previous["shell_pid"], previous["shell_birth"])

                    assert peer.action("text", pane_id, text="exit\r")["type"] == "ack"
                    peer.socket.close()
                    peer = None

                    assert frontend.wait(timeout=20) == 0, "GPUI must quit cleanly after the last shell exits"
                    assert owner.exited(5000), "Owner must stop naturally before cleanup"
                    assert shell.exited(5000), "Original shell must exit before cleanup"
                    exit_code = wintypes.DWORD()
                    assert owner.api.GetExitCodeProcess(owner.handle, ctypes.byref(exit_code))
                    assert exit_code.value == 0, f"Owner exited non-zero: {exit_code.value}"
                    assert not descriptor.exists(), "Closed owner must remove its descriptor"
                    time.sleep(5.0)
                    assert not descriptor.exists(), "No reconnect loop may restart the owner"

                    log_text = gpui_log.read_text(encoding="utf-8", errors="replace")
                    for bad in STARTUP_ERROR_MARKERS:
                        assert bad not in log_text, f"Startup error logged ({bad}): {log_text}"

                    cycles.append(
                        {
                            "cycle": cycle,
                            "session": workspace,
                            "terminal_id": pane_id,
                            "marker": marker,
                            "pane_count": len(panes),
                            "server_pid": owner.pid,
                            "server_birth": owner.birth,
                            "shell_pid": shell.pid,
                            "shell_birth": shell.birth,
                            "natural_shutdown": True,
                        }
                    )
                    (directory / "report.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
                finally:
                    if peer is not None:
                        try:
                            peer.socket.close()
                        except OSError:
                            pass
                    if frontend is not None and frontend.poll() is None:
                        kill_owned_pid_tree(frontend.pid)
                        try:
                            frontend.wait(timeout=5)
                        except subprocess.TimeoutExpired:
                            frontend.kill()
                            frontend.wait(timeout=5)
                    for process in reversed(watched):
                        process.cleanup()
        print("WINDOWS_GPUI_RELAUNCH_PASS", directory)
        return 0
    finally:
        scrub_token_files(directory)
        scrub_token_files(temp_dir)
        runtime.cleanup()
        if short_temp_ctx is not None:
            short_temp_ctx.cleanup()


if __name__ == "__main__":
    raise SystemExit(main())
