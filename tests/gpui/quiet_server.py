"""A private server for the quiet measurement scripts: its own HOME and settings,
never the user's sessions or panel layout."""
import hashlib
import json
import os
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tests/support"))
from e2e_server import PrivateServer  # noqa: E402, F401
from private_session_e2e import PrivateClient  # noqa: E402

AREA = [52, 42, 808, 462]


class Server:
    def __init__(self, server):
        self.server = server

    def client(self):
        return PrivateClient(json.loads(self.server.descriptor.read_text())["local"], "$1")

    def set_area(self):
        c = self.client()
        try:
            state = c.topology["workspace_state"]
            edit = dict(op="tab", tab=1, layout=state["layout"]["tabs"]["1"], settings=dict(area=AREA))
            c.action("workspace_edit", expected_revision=state["revision"], edit=edit)
        finally:
            c.socket.close()


def isolated_env(folder):
    env = {k: v for k, v in os.environ.items() if not k.startswith(("GFT_", "GRAFFITTY_", "DYLD_"))}
    env["HOME"] = str(folder / "home")
    env.update({f"XDG_{k}_HOME": str(folder / k.lower()) for k in ("CONFIG", "STATE", "DATA", "CACHE")})
    for path in (folder / "home", folder / "config/graffitty"):
        path.mkdir(parents=True, exist_ok=True)
    (folder / "config/graffitty/client.toml").write_text('language="en-US"\n[terminal]\ncopy_on_select="none"\n')
    return env


class Invalid(RuntimeError):
    """The run cannot be judged: rerun it."""


LIVE_LAYOUT = Path.home() / ".local/state/graffitty/list-docks.json"


def live_layout_hash():
    return hashlib.sha256(LIVE_LAYOUT.read_bytes()).hexdigest() if LIVE_LAYOUT.exists() else None
