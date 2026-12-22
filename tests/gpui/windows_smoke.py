"""Isolated Windows interactive GPUI smoke driver.

Launches `graffitty-gpui.exe --smoke-test` with `cmd.exe`, isolated per-test
XDG/temp directories, and an explicit `GRAFFITTY_SERVER` (`gft.exe`). Because
`--smoke-test` unconditionally skips `app_socket::hand_over` and creates its own
`Connection::isolated()` server (`frontends/gpui/src/main.rs:5163-5179`), this
driver starts no extra server and never contacts any running user instance.
"""
from __future__ import annotations

import argparse, ctypes, json, os, shlex, subprocess, sys, tempfile, time
from ctypes import wintypes
from pathlib import Path

BASIC_MARKER = (
    "Passed GPUI input, terminal replay, new tab, split pane, copy mode, "
    "Unicode composition, and command palette."
)
EXPANSION_MARKER = "Expanded pane, focus and dimensions survived the session round trip."
SESSION_WIRE_MARKER = "GPU wire drew output->input and faded in over "
FAILURE_MARKERS = ("GPUI smoke failed:", "Configuration error:")

# Slim safe cross-platform smoke flags -> required printed markers (smoke.rs).
SAFE_SMOKE_MARKERS: dict[str, tuple[str, ...]] = {
    "--smoke-test": (BASIC_MARKER,),
    "--test-expansion-session": (EXPANSION_MARKER,),
    "--test-session-wires": (SESSION_WIRE_MARKER, EXPANSION_MARKER),
    "--test-last-session": ("Passed Last Session round trip.",),
    "--test-pane-drop": ("Passed GPUI pane-drop regression.",),
    "--test-mod-timer": ("Render and timer actions ran with docks hidden and no pointer input.",),
    "--test-terminal-links": ("Passed terminal hyperlink context menu smoke.",),
}
SAFE_MODIFIERS = frozenset({"--no-fx", "--world=flat-2d", "--world=flat-3d"})

SCRUB_PREFIXES = (
    "GRAFFITTY_", "GFT_", "CODEX_", "CLAUDE_", "XDG_", "OPENAI_", "ANTHROPIC_",
    "GEMINI_", "GOOGLE_", "AWS_", "AZURE_", "GCP_", "SSH_", "GITHUB_", "GH_",
    "NPM_", "CARGO_REGISTRY_", "HF_", "HUGGING_FACE_",
)
SCRUB_SUBSTRINGS = (
    "TOKEN", "SECRET", "PASSWORD", "PASSWD", "API_KEY", "APIKEY",
    "PRIVATE_KEY", "CREDENTIAL", "AUTH", "COOKIE", "SESSION_KEY",
)
TOKEN_FILENAMES = frozenset({"auth.json", "server.json", "secrets.toml", "session.json"})
HOLDER_PROBE = Path("gr-client-000000") / "server.holder.00000000.sock"
MAX_UNIX_SOCKET_BYTES = 104


def require_interactive_windows_session() -> dict[str, object]:
    """Fail early with no process launched if not on an interactive Windows desktop."""
    if os.name != "nt":
        raise RuntimeError("BLOCKED: tests/gpui/windows_smoke.py requires Windows.")
    kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
    user32 = ctypes.WinDLL("user32", use_last_error=True)
    kernel32.ProcessIdToSessionId.argtypes = [wintypes.DWORD, ctypes.POINTER(wintypes.DWORD)]
    kernel32.ProcessIdToSessionId.restype = wintypes.BOOL
    user32.GetProcessWindowStation.restype = wintypes.HANDLE
    user32.GetUserObjectInformationW.argtypes = [
        wintypes.HANDLE, ctypes.c_int, wintypes.LPVOID, wintypes.DWORD, ctypes.POINTER(wintypes.DWORD),
    ]
    user32.GetUserObjectInformationW.restype = wintypes.BOOL

    class _Flags(ctypes.Structure):
        _fields_ = [("inherit", wintypes.BOOL), ("reserved", wintypes.BOOL), ("flags", wintypes.DWORD)]

    session_id, flags, needed = wintypes.DWORD(), _Flags(), wintypes.DWORD()
    if not kernel32.ProcessIdToSessionId(os.getpid(), ctypes.byref(session_id)):
        raise ctypes.WinError(ctypes.get_last_error())
    station = user32.GetProcessWindowStation()
    if not station or not user32.GetUserObjectInformationW(
        station, 1, ctypes.byref(flags), ctypes.sizeof(flags), ctypes.byref(needed),
    ):
        raise ctypes.WinError(ctypes.get_last_error())
    visible = bool(flags.flags & 1)  # WSF_VISIBLE
    if session_id.value == 0 or not visible:
        raise RuntimeError(
            "BLOCKED: GPUI cannot open windows in non-interactive Session 0 or a non-visible "
            "window station (fork/gpui-windows/src/platform.rs:check_can_show_windows; "
            f"session={session_id.value}, visible={visible}). No process was launched."
        )
    return {"session_id": int(session_id.value), "visible_station": True}


def parse_smoke_flags(raw_flags: list[str], raw_str: str | None) -> tuple[list[str], list[str]]:
    tokens = (shlex.split(raw_str) if raw_str else []) + [t for item in raw_flags for t in shlex.split(item)]
    if not tokens:
        return ["--smoke-test"], [BASIC_MARKER]
    flags: list[str] = []
    for token in tokens:
        if token not in SAFE_SMOKE_MARKERS and token not in SAFE_MODIFIERS:
            raise ValueError(f"Unapproved smoke flag: {token!r} (use --list-flags)")
        if token not in flags:
            flags.append(token)
    if "--test-session-wires" in flags and "--test-expansion-session" not in flags:
        flags.insert(0, "--test-expansion-session")
    specific = [f for f in flags if f != "--smoke-test" and f in SAFE_SMOKE_MARKERS]
    if len(specific) > 1 and set(specific) != {"--test-expansion-session", "--test-session-wires"}:
        raise ValueError(f"Combine only one smoke test mode per run (got {specific})")
    if "--smoke-test" not in flags:
        flags.insert(0, "--smoke-test")
    markers = list(dict.fromkeys(m for f in specific for m in SAFE_SMOKE_MARKERS[f])) if specific else [BASIC_MARKER]
    return flags, markers


def resolve_binary(cli_value: Path | None, env_var: str, label: str) -> Path:
    raw = cli_value or (Path(os.environ[env_var]) if os.environ.get(env_var) else None)
    if raw is None:
        raise ValueError(f"Explicit {label} path required via CLI flag or {env_var}")
    resolved = raw.expanduser().resolve()
    if not resolved.is_file():
        raise FileNotFoundError(f"{label} binary not found: {resolved}")
    return resolved


def prepare_short_temp_dir(run_dir: Path) -> tuple[Path, tempfile.TemporaryDirectory[str] | None]:
    """Ensure TEMP/TMP leaves room for Connection::isolated() Windows holder sockets."""
    preferred = run_dir / "tmp"
    if len(os.fsencode(preferred / HOLDER_PROBE)) < MAX_UNIX_SOCKET_BYTES:
        preferred.mkdir(parents=True, exist_ok=True)
        return preferred, None
    short_ctx = tempfile.TemporaryDirectory(prefix="gft-t-")
    short_dir = Path(short_ctx.name).resolve()
    if len(os.fsencode(short_dir / HOLDER_PROBE)) >= MAX_UNIX_SOCKET_BYTES:
        short_ctx.cleanup()
        raise RuntimeError(f"Temporary directory too deep for Windows holder sockets: {short_dir}")
    return short_dir, short_ctx


def build_isolated_env(run_dir: Path, temp_dir: Path, server_bin: Path, gpui_bin: Path) -> dict[str, str]:
    env = {
        k: v for k, v in os.environ.items()
        if not k.upper().startswith(SCRUB_PREFIXES)
        and not any(part in k.upper() for part in SCRUB_SUBSTRINGS)
    }
    for kind in ("CONFIG", "STATE", "DATA", "CACHE"):
        folder = run_dir / kind.lower()
        folder.mkdir(parents=True, exist_ok=True)
        env[f"XDG_{kind}_HOME"] = str(folder)
    env["TEMP"] = env["TMP"] = str(temp_dir)
    if "LOCALAPPDATA" in os.environ:
        env.setdefault("MISE_DATA_DIR", os.environ.get("MISE_DATA_DIR", str(Path(os.environ["LOCALAPPDATA"]) / "mise")))
    env.update(
        GRAFFITTY_TEST_SERVER=str(server_bin), GRAFFITTY_TEST_GPUI=str(gpui_bin),
        GRAFFITTY_SERVER=str(server_bin), GRAFFITTY_BIN=str(server_bin), PYTHONIOENCODING="utf-8",
    )
    return env


def scrub_token_files(directory: Path) -> None:
    if directory.is_dir():
        for path in directory.rglob("*"):
            if path.is_file() and (path.name in TOKEN_FILENAMES or path.suffix == ".token"):
                path.unlink(missing_ok=True)


def kill_owned_pid_tree(pid: int) -> None:
    if pid > 0 and os.name == "nt":
        subprocess.run(["taskkill.exe", "/PID", str(pid), "/T", "/F"], capture_output=True, timeout=15, check=False)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--server", type=Path, help="Explicit gft.exe path (or GRAFFITTY_TEST_SERVER).")
    parser.add_argument("--gpui", type=Path, help="Explicit graffitty-gpui.exe path (or GRAFFITTY_TEST_GPUI).")
    parser.add_argument("--smoke-flag", action="append", default=[], help="Repeatable approved smoke flag.")
    parser.add_argument("--smoke-flags", default=None, help="Whitespace-separated approved smoke flags.")
    parser.add_argument("--timeout", type=int, default=90, help="GPUI timeout in seconds (default: 90).")
    parser.add_argument("--evidence", type=Path, help="Fresh evidence directory (default: auto-cleaned temp dir).")
    parser.add_argument("--keep-dir", action="store_true", help="Keep auto-created temporary directory.")
    parser.add_argument("--list-flags", action="store_true", help="Print approved safe smoke flags and exit.")
    args = parser.parse_args(argv)

    if args.list_flags:
        print("\n".join(sorted((*SAFE_SMOKE_MARKERS, *SAFE_MODIFIERS))))
        return 0

    try:
        session_info = require_interactive_windows_session()
        smoke_flags, expected_markers = parse_smoke_flags(args.smoke_flag, args.smoke_flags)
        server_bin = resolve_binary(args.server, "GRAFFITTY_TEST_SERVER", "server (gft.exe)")
        gpui_bin = resolve_binary(args.gpui, "GRAFFITTY_TEST_GPUI", "GPUI (graffitty-gpui.exe)")
    except Exception as error:
        print(f"[windows_smoke] {error}", file=sys.stderr)
        return 2

    run_temp_ctx = short_temp_ctx = None
    if args.evidence is not None:
        run_dir = args.evidence.resolve(); run_dir.mkdir(parents=True, exist_ok=False)
    elif args.keep_dir:
        run_dir = Path(tempfile.mkdtemp(prefix="gft-win-gpui-")).resolve()
    else:
        run_temp_ctx = tempfile.TemporaryDirectory(prefix="gft-win-gpui-")
        run_dir = Path(run_temp_ctx.name).resolve()

    temp_dir: Path | None = None
    try:
        temp_dir, short_temp_ctx = prepare_short_temp_dir(run_dir)
        env = build_isolated_env(run_dir, temp_dir, server_bin, gpui_bin)
        gpui_log, app_log = run_dir / "gpui.log", run_dir / "gpui-app.log"
        command = [str(gpui_bin), *smoke_flags, "--shell=cmd.exe", "--log-file", str(app_log)]
        started, timed_out, exit_code, child_pid = time.monotonic(), False, None, None
        with gpui_log.open("wb") as log_file:
            proc = subprocess.Popen(
                command, env=env, cwd=str(run_dir), stdin=subprocess.DEVNULL,
                stdout=log_file, stderr=subprocess.STDOUT,
                creationflags=getattr(subprocess, "CREATE_NEW_PROCESS_GROUP", 0),
            )
            child_pid = proc.pid
            try:
                exit_code = proc.wait(timeout=args.timeout)
            except subprocess.TimeoutExpired:
                timed_out = True
                kill_owned_pid_tree(proc.pid)
                try: proc.wait(timeout=5)
                except subprocess.TimeoutExpired: proc.kill(); proc.wait(timeout=5)
                exit_code = proc.returncode
            except BaseException:
                if proc.poll() is None: kill_owned_pid_tree(proc.pid)
                raise

        output = gpui_log.read_text(encoding="utf-8", errors="replace") if gpui_log.is_file() else ""
        missing_markers = [m for m in expected_markers if m not in output]
        failure_hits = [m for m in FAILURE_MARKERS if m in output]
        passed = (not timed_out) and exit_code == 0 and not missing_markers and not failure_hits
        report = {
            "status": "PASS" if passed else ("TIMEOUT" if timed_out else "FAIL"),
            "exit_code": exit_code, "timed_out": timed_out,
            "duration_s": round(time.monotonic() - started, 3),
            "session": session_info, "server": {"binary": str(server_bin), "mode": "Connection::isolated"},
            "gpui": {"pid": child_pid, "binary": str(gpui_bin), "flags": smoke_flags},
            "expected_markers": expected_markers, "missing_markers": missing_markers, "failure_hits": failure_hits,
            "logs": {"gpui_log": str(gpui_log), "app_log": str(app_log)}, "evidence_dir": str(run_dir),
        }
        scrub_token_files(run_dir)
        if temp_dir is not None: scrub_token_files(temp_dir)
        if run_temp_ctx is None:
            (run_dir / "report.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
        print(json.dumps(report, indent=2))
        return 0 if passed else 1
    finally:
        scrub_token_files(run_dir)
        if temp_dir is not None: scrub_token_files(temp_dir)
        if short_temp_ctx is not None: short_temp_ctx.cleanup()
        if run_temp_ctx is not None: run_temp_ctx.cleanup()


if __name__ == "__main__":
    raise SystemExit(main())
