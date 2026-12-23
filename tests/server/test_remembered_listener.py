# /// script
# requires-python = ">=3.11"
# dependencies = ["websocket-client>=1.8,<2"]
# ///
"""The sharing dialog's listener lives in remembered.toml and survives a server restart.

Private servers on loopback only; no app window and no real profile."""
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import tomllib
import unittest
from unittest.mock import patch

from test_session_transfer import Peer, PrivateServer, TEST_SHELL, _isolated_env
import e2e_server

# The client owns these; the server must add its own table and keep the rest.
CLIENT_STATE = """\
# Written by the client
[effects]
profile = "off"

[docks]
width = 312

[windows.display-1]
workspace = "main"
tab = 7
"""
SERVER_CONFIG = "# Keep this comment\n[terminal]\nlogin_shell = false\n"


class RememberedListenerTests(unittest.TestCase):
    def launch(self, root, name, config, remembered=None):
        """PrivateServer needs a new directory, so state is copied in just before it spawns."""
        env = _isolated_env(root)
        env.update(HOME=str(root / "home"), USERPROFILE=str(root / "home"))
        server = PrivateServer(env, root / name, TEST_SHELL, config=config)
        spawn = subprocess.Popen

        def seed(*args, **options):
            if remembered is not None:
                (server.descriptor.parent / "remembered.toml").write_bytes(remembered)
            return spawn(*args, **options)

        with patch.object(e2e_server.subprocess, "Popen", side_effect=seed):
            server.__enter__()
        self.addCleanup(self.stop, server)
        return server

    @staticmethod
    def stop(server):
        if server.process.poll() is None:
            server.__exit__(None, None, None)

    def connect(self, server):
        local = Peer(json.loads(server.descriptor.read_text())["local"], new=True)
        self.addCleanup(local.socket.close)
        return local

    def assert_listening(self, server, port):
        remote = json.loads(server.descriptor.read_text())["remote"]
        self.assertEqual(remote["url"], f"ws://127.0.0.1:{port}")
        with socket.create_connection(("127.0.0.1", port), timeout=5):
            pass

    def test_saved_listener_keeps_other_files_and_returns_on_the_next_launch(self):
        with tempfile.TemporaryDirectory(prefix="gft-rem-", dir=None if os.name == "nt" else "/tmp") as folder:
            # Stop the servers before their directory goes, also after a failure.
            try:
                self.check(Path(folder).resolve())
            finally:
                self.doCleanups()

    def check(self, root):
        (root / "home").mkdir()
        config = root / "server.toml"
        config.write_text(SERVER_CONFIG)
        config.chmod(0o444)
        before = config.stat()
        with socket.socket() as probe:
            probe.bind(("127.0.0.1", 0))
            port = probe.getsockname()[1]
        choice = {"enabled": True, "bind_address": "127.0.0.1", "port": port}

        first = self.launch(root, "first", config, CLIENT_STATE.encode())
        state = first.descriptor.parent / "remembered.toml"
        local = self.connect(first)
        pane = local.topology["panes"][0]["id"]
        self.assertIsNone(json.loads(first.descriptor.read_text())["remote"], "sharing starts off")
        saved = local.action("auth_reload", rotate=False, remote=choice)
        self.assertEqual(saved["type"], "ack", saved.get("message"))
        self.assertEqual((saved["result"]["bind_address"], saved["result"]["port"]), ("127.0.0.1", port))
        self.assert_listening(first, port)
        self.assertEqual(local.sync()["panes"][0]["id"], pane, "the session stays attached")

        remembered = state.read_bytes()
        text = remembered.decode()
        self.assertIn("# Written by the client", text)
        self.assertEqual(tomllib.loads(text), {**tomllib.loads(CLIENT_STATE), "server": {"remote": choice}})
        local.socket.close()
        self.stop(first)
        with self.assertRaises(OSError, msg="the first server must release the port"):
            socket.create_connection(("127.0.0.1", port), timeout=1).close()

        second = self.launch(root, "second", config, remembered)
        self.assert_listening(second, port)
        local = self.connect(second)
        current = local.action("auth_settings")["result"]
        self.assertEqual((current["bind_address"], current["port"], current["remote_error"]),
                         ("127.0.0.1", port, None))
        self.assertEqual((second.descriptor.parent / "remembered.toml").read_bytes(), remembered)

        after = config.stat()
        self.assertEqual(config.read_text(), SERVER_CONFIG)
        # The same inode: the read-only file was not replaced either.
        self.assertEqual((after.st_ino, after.st_mode, after.st_mtime_ns),
                         (before.st_ino, before.st_mode, before.st_mtime_ns))


if __name__ == "__main__":
    unittest.main()
