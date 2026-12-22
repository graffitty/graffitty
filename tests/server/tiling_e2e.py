#!/usr/bin/env python3
# /// script
# dependencies = ["websocket-client", "cryptography"]
# ///
"""Test `gft tiling` from a live pane on a private headless server, with no window attached.

- The server answers the shared layout commands: status, layout, split,
  new-window, move, join-with, balance-sizes.
- `tiling view` and `tiling focus` change one window's view; without a window
  they fail with `frontend_unavailable` instead of an unknown method.
"""

import json
import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path

sys.path[:0] = [str(Path(__file__).resolve().parents[2] / d) for d in ("tests/support",)]
from headless_remote_e2e import BINARY, Client  # noqa: E402


def main():
    checks = []
    with tempfile.TemporaryDirectory(prefix="gr-tiling-") as tmp:
        tmp = Path(tmp)
        path = tmp / "server.json"
        env = dict(os.environ, SHELL="/bin/sh")
        env.pop("DISPLAY", None)
        server = subprocess.Popen(
            [BINARY, "server", "--listen", "127.0.0.1:0", "--connection", path, "--auth-file", tmp / "auth.json"],
            env=env, stdout=subprocess.DEVNULL, stderr=(tmp / "server.log").open("w"),
        )
        try:
            for _ in range(200):
                if path.exists():
                    break
                assert server.poll() is None, (tmp / "server.log").read_text()
                time.sleep(0.05)
            client = Client(json.loads(path.read_text()), "alpha")
            root = client.topology["panes"][0]["id"]
            client.has_output(root, "$")
            step = 0

            def gft(*args):
                nonlocal step
                step += 1
                out = tmp / f"{step}.json"
                # printf, so the echoed command line never shows the marker itself.
                client.text(root, f'"$GRAFFITTY_BIN" tiling {" ".join(args)} > {out}; printf "DONE_%s\\n" {step}\r')
                client.has_output(root, f"DONE_{step}")
                return json.loads(out.read_text())

            status = gft("status")["result"]
            assert [p["pane"] for p in status["panes"]] == [f"t{root}"], status
            checks.append("status answers with no window attached")

            assert gft("layout", "h_tiles")["result"]["tiling"] is True
            assert gft("split", "vertical")["result"]["split"] == "vertical"
            second = gft("new-window")["result"]["created"]
            third = gft("new-window")["result"]["created"]
            status = gft("status")["result"]
            assert {p["pane"] for p in status["panes"]} == {f"t{root}", second, third}, status
            assert status["tiles"]["axis"] == "v", status["tiles"]
            checks.append("layout, split and new-window change the shared layout")

            # The topology every client draws from carries the change.
            tab = str(status["tab"])
            client.until(lambda: len(client.topology["workspace_state"]["layout"]["tabs"][tab]["windows"]) == 3)
            checks.append("clients receive the server's layout")

            focused = status["focused"]
            expanded = gft("expand-pane-to-main-view")["result"]
            assert expanded["expanded"] == focused and expanded["tiles"] == status["tiles"]
            restored = gft("expand-pane-to-main-view")["result"]
            assert restored["expanded"] is None and restored["panes"] == status["panes"]
            checks.append("expand and restore the focused pane without changing the split")
            moved = gft("move", "up")
            if "error" in moved:
                assert moved["error"]["code"] == "no_neighbor", moved
                moved = gft("move", "down")
            assert "result" in moved and moved["result"]["focused"] == focused, moved
            joined = gft("join-with", "up")
            if "error" in joined:
                assert joined["error"]["code"] == "no_neighbor", joined
                joined = gft("join-with", "down")
            assert "result" in joined, joined
            assert "result" in gft("balance-sizes")
            checks.append("move, join-with and balance-sizes run on the server")

            for args in (("view", "overview"), ("focus", "left")):
                error = gft(*args)["error"]
                assert error["code"] == "frontend_unavailable", error
                assert "Graffitty window" in error["message"], error
            checks.append("view and focus report that no window is open")
            client.ws.close()
        finally:
            server.terminate()
            server.wait(timeout=10)
    for check in checks:
        print("PASS", check)
    print("TILING_E2E_PASS")


if __name__ == "__main__":
    main()
