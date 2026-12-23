"""A private folder and environment for tests that open Graffitty on a Windows desktop."""
from __future__ import annotations

import ctypes
import os
import subprocess
import tempfile
from ctypes import wintypes
from pathlib import Path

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
        raise RuntimeError("BLOCKED: this test requires Windows.")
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
