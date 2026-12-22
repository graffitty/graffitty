"""Save a checkpoint of This Computer with no GPUI window open.

Runs the ignored `checkpoints::machine` test non-interactively against a
disposable private server on macOS, Linux, and Windows: first with no sessions,
then with one whose frontend has gone.
Build gft (or set GRAFFITTY_TEST_SERVER) first; cargo builds the test binary.
"""
from __future__ import annotations

import os
from pathlib import Path
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tests/support"))
from e2e_server import PrivateServer

TEST = "checkpoints::machine::tests::this_computer_without_a_window_previews_and_saves_on_a_real_server"

SCRUB_PREFIXES = (
    "GFT_", "GRAFFITTY_", "XDG_", "CODEX_", "CLAUDE_", "OPENAI_", "ANTHROPIC_",
    "GEMINI_", "GOOGLE_", "AWS_", "AZURE_", "GCP_", "SSH_", "GITHUB_", "GH_",
    "NPM_", "CARGO_REGISTRY_", "HF_", "HUGGING_FACE_",
)
SCRUB_SUBSTRINGS = (
    "TOKEN", "SECRET", "PASSWORD", "PASSWD", "API_KEY", "APIKEY",
    "PRIVATE_KEY", "CREDENTIAL", "AUTH", "COOKIE", "SESSION_KEY",
)


def resolve_test_server() -> Path | None:
    raw = os.environ.get("GRAFFITTY_TEST_SERVER")
    if not raw:
        return None
    resolved = Path(raw).expanduser().resolve()
    if not resolved.is_file():
        raise FileNotFoundError(f"GRAFFITTY_TEST_SERVER binary not found: {resolved}")
    return resolved


def build_isolated_env(directory: Path, home: Path) -> dict[str, str]:
    override_keys = (
        {"HOME", "USERPROFILE", "TEMP", "TMP", "PYTHONIOENCODING"}
        if os.name == "nt"
        else {"HOME", "SHELL", "LANG"}
    )
    env = {
        key: value
        for key, value in os.environ.items()
        if key.upper() not in override_keys
        and not key.upper().startswith(SCRUB_PREFIXES)
        and not any(part in key.upper() for part in SCRUB_SUBSTRINGS)
    }
    present = {key.upper() for key in env}
    # Cargo and rustup keep their own homes; the server gets a fresh isolated one.
    if "CARGO_HOME" not in present:
        env["CARGO_HOME"] = str(home / ".cargo")
    if "RUSTUP_HOME" not in present:
        env["RUSTUP_HOME"] = str(home / ".rustup")
    for kind in ("DATA", "STATE", "CONFIG", "CACHE"):
        folder = directory / kind.lower()
        folder.mkdir(parents=True, exist_ok=True)
        env[f"XDG_{kind}_HOME"] = str(folder)
    if os.name == "nt":
        temp_dir = directory / "tmp"
        temp_dir.mkdir(parents=True, exist_ok=True)
        local_app_data = os.environ.get("LOCALAPPDATA")
        if local_app_data and "MISE_DATA_DIR" not in present:
            env["MISE_DATA_DIR"] = os.environ.get(
                "MISE_DATA_DIR", str(Path(local_app_data) / "mise")
            )
        env.update(
            HOME=str(directory),
            USERPROFILE=str(directory),
            TEMP=str(temp_dir),
            TMP=str(temp_dir),
            PYTHONIOENCODING="utf-8",
        )
    else:
        env.update(HOME=str(directory), SHELL="/bin/sh", LANG="en_US.UTF-8")
    return env


def main():
    home = Path.home()
    explicit_server = resolve_test_server()
    prev_test_server = os.environ.get("GRAFFITTY_TEST_SERVER")
    temp_parent = None if os.name == "nt" else "/tmp"
    shell = "cmd.exe" if os.name == "nt" else "/bin/sh"
    try:
        if explicit_server is not None:
            os.environ["GRAFFITTY_TEST_SERVER"] = str(explicit_server)
        with tempfile.TemporaryDirectory(
            prefix="gft-checkpoints-",
            dir=temp_parent,
            ignore_cleanup_errors=(os.name == "nt"),
        ) as directory:
            root = Path(directory).resolve()
            env = build_isolated_env(root, home)
            with PrivateServer(env, root, shell):
                subprocess.run(
                    [
                        "cargo", "test", "-p", "graffitty-gpui", "--bin", "graffitty-gpui", "--",
                        "--ignored", "--exact", TEST,
                    ],
                    cwd=ROOT,
                    env=env,
                    stdin=subprocess.DEVNULL,
                    check=True,
                    timeout=900,
                )
    finally:
        if prev_test_server is None:
            os.environ.pop("GRAFFITTY_TEST_SERVER", None)
        else:
            os.environ["GRAFFITTY_TEST_SERVER"] = prev_test_server


if __name__ == "__main__":
    main()
