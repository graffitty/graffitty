"""Exercise the host settings dialog against a private owner and encrypted clients."""
from contextlib import ExitStack
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import time
import tomllib
import unittest

from test_session_transfer import Peer, PrivateServer, ROOT


class HostRemoteSettingsTests(unittest.TestCase):
    def test_listener_noop_and_failed_rebind_keep_the_live_socket(self):
        from test_terminal_scene import Owner, Peer as NetworkPeer

        with Owner(network=True, empty=True) as owner, socket.socket() as occupied:
            descriptor = json.loads(owner.descriptor.read_text())
            local = Peer(descriptor["local"])

            def sync_viewer(request):
                viewer.send(type="sync", request=request)
                deadline = time.monotonic() + 10
                while time.monotonic() < deadline:
                    reply, _ = viewer.read()
                    if reply.get("request") == request:
                        self.assertEqual(reply["type"], "ack")
                        return
                self.fail("The original remote viewer stopped answering sync")

            with ExitStack() as connections:
                connections.callback(local.socket.close)
                viewer = NetworkPeer(descriptor, network=True)
                connections.callback(viewer.socket.close)
                sync_viewer(1)
                initial = local.action("auth_settings")["result"]
                address, port = initial["bind_address"], initial["port"]
                remote = dict(enabled=True, bind_address=address, port=port)
                saved = local.action("auth_reload", rotate=False, remote=remote)
                self.assertEqual(saved["type"], "ack")
                sync_viewer(2)
                self.assertTrue(saved["result"]["temporary_password"] == initial["temporary_password"])
                occupied.bind((address, 0))
                occupied.listen()
                failed = local.action("auth_reload", rotate=False,
                                      remote=dict(remote, port=occupied.getsockname()[1]))
                self.assertEqual(failed["type"], "error")
                sync_viewer(3)
                current = local.action("auth_settings")["result"]
                self.assertEqual((current["bind_address"], current["port"]), (address, port))
                self.assertTrue(current["temporary_password"] == initial["temporary_password"])
                with socket.create_connection((address, port), timeout=5):
                    pass
                self.assertEqual(local.action("sync")["type"], "ack")

    def test_live_listener_and_manual_password(self):
        with tempfile.TemporaryDirectory(prefix="gft-host-", dir=None if os.name == "nt" else "/tmp") as folder:
            root = Path(folder)
            env = {k: v for k, v in os.environ.items() if not k.startswith("GRAFFITTY_")}
            for kind in ("CONFIG", "STATE", "CACHE", "DATA"):
                env[f"XDG_{kind}_HOME"] = str(root / kind.lower())
            config = root / "config/graffitty/server.toml"
            config.parent.mkdir(parents=True)
            config.write_text("# Keep this comment\n[terminal]\nlogin_shell = false\n")
            config.chmod(0o640)
            original = config.read_bytes()
            with socket.socket() as probe:
                probe.bind(("127.0.0.1", 0))
                port = probe.getsockname()[1]
            with socket.socket() as occupied, PrivateServer(env, root, None if os.name == "nt" else "/bin/sh") as server:
                occupied.bind(("127.0.0.1", 0))
                occupied.listen()
                env["GRAFFITTY_TEST_TAKEN_PORT"] = str(occupied.getsockname()[1])
                local = Peer(json.loads(server.descriptor.read_text())["local"], new=True)
                try:
                    pane = local.topology["panes"][0]["id"]
                    env.update(GRAFFITTY_TEST_LISTEN_PORT=str(port), GRAFFITTY_TEST_AUTH_PATH=str(server.directory / "auth.json"))
                    run = subprocess.run(["godot", "--headless", "--path", str(ROOT / "frontends/godot/project"),
                                          "--script", "tests/remote_listener_settings_smoke.gd"],
                                         env=env, capture_output=True, text=True, timeout=120)
                    self.assertEqual(run.returncode, 0, run.stdout + run.stderr)
                    self.assertNotIn("SCRIPT ERROR:", run.stderr)
                    self.assertIn("New password authenticates", run.stdout)
                    self.assertEqual(local.sync()["panes"][0]["id"], pane)
                    self.assertEqual(json.loads(server.descriptor.read_text())["pid"], server.process.pid)
                    self.assertEqual(config.read_bytes(), original)
                    source = (server.descriptor.parent / "remembered.toml").read_text()
                    self.assertEqual(tomllib.loads(source)["server"]["remote"], {"enabled": False, "bind_address": "0.0.0.0", "port": port})
                    if os.name != "nt":
                        self.assertEqual(config.stat().st_mode & 0o777, 0o640)
                finally:
                    local.socket.close()
