"""A late Chromium resize after close is `pane_closed` only in its own workspace.

A real disposable server runs a placeholder Chromium host that never connects,
so no CEF build is needed. `chromium.create` registers a real `cN` pane, and
`chromium.close` retires it through the server's normal close path. GPUI sends
the late resize this way: `rpc` from the owner, `chromium.command`, `resize`.
"""
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT / "tests/support"), str(ROOT / "tests/server")]
from e2e_server import PrivateServer
from test_session_transfer import Peer


def resize(peer, pane, chromium, action="resize"):
    return peer.action("rpc", pane, method="chromium.command", params={
        "chromium": chromium, "action": action, "args": {"width": 640, "height": 480}})


@unittest.skipUnless(os.name == "posix", "The placeholder Chromium host is a POSIX script")
class StaleChromiumResizeTests(unittest.TestCase):
    def test_late_resize_after_close_is_pane_closed_here_and_invalid_target_elsewhere(self):
        # macOS holder sockets must fit SUN_LEN.
        with tempfile.TemporaryDirectory(prefix="gft-stale-",
                                         dir="/tmp" if sys.platform == "darwin" else None) as folder:
            root = Path(folder).resolve()
            env = {k: v for k, v in os.environ.items() if not k.upper().startswith(("GRAFFITTY_", "GFT_"))}
            for kind in ("CONFIG", "STATE", "CACHE", "DATA"):
                env[f"XDG_{kind}_HOME"] = str(root / kind.lower())
            host = root / "placeholder-chromium-host"
            # Never opens the control socket; the server stops it on close.
            host.write_text("#!/bin/sh\nexec sleep 60\n")
            host.chmod(0o755)
            env["GRAFFITTY_CHROMIUM_HOST"] = str(host)
            with PrivateServer(env, root, "/bin/sh") as server:
                local = json.loads(server.descriptor.read_text())["local"]
                main = Peer(local, "stale-main", new=True)
                other = Peer(local, "stale-other", new=True)
                try:
                    self.assertNotEqual(main.workspace, other.workspace)
                    owner = main.topology["panes"][0]["id"]
                    stranger = other.topology["panes"][0]["id"]
                    log = lambda: (server.directory / "server.log").read_text(errors="replace")

                    created = main.action("rpc", owner, method="chromium.create", params={"url": "about:blank"})
                    self.assertNotIn("error", created, log())
                    chromium = created["result"]["chromium"]
                    self.assertRegex(chromium, r"^c[1-9][0-9]*$")
                    # Another workspace cannot see a live Chromium either.
                    live_elsewhere = resize(other, stranger, chromium)
                    self.assertEqual(live_elsewhere.get("error", {}).get("code"), "invalid_target", live_elsewhere)

                    closed = main.action("rpc", owner, method="chromium.close", params={"chromium": chromium})
                    self.assertNotIn("error", closed, log())
                    self.assertEqual(closed["result"], {"closed": chromium})
                    self.assertNotIn(chromium, [f"c{c['id'] - (1 << 32)}" for c in main.sync()["chromiums"]])

                    # The owner's workspace: a resize sent before it saw the close.
                    late = resize(main, owner, chromium)
                    self.assertEqual(late["type"], "error", late)
                    self.assertEqual(late["error"], {"code": "pane_closed", "message": "Pane is closed"})
                    # Only a resize is stale. Other actions, and an id that never existed, stay real errors.
                    for reply in (resize(main, owner, chromium, action="tab-new"), resize(main, owner, "c999")):
                        self.assertEqual(reply.get("error", {}).get("code"), "invalid_target", reply)

                    # Another workspace learns nothing: the reply matches the live-pane reply.
                    late_elsewhere = resize(other, stranger, chromium)
                    self.assertEqual(late_elsewhere.get("error"), live_elsewhere["error"], late_elsewhere)
                    self.assertIsNone(server.process.poll(), log())
                finally:
                    main.socket.close()
                    other.socket.close()


if __name__ == "__main__":
    unittest.main()
