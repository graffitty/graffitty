"""Verify a WebSocket save writes only to the selected server's history."""

import json
from pathlib import Path
import unittest

from test_terminal_scene import Owner, Peer


def request(peer, number, kind, **args):
    peer.send(type=kind, request=number, **args)
    while True:
        reply, _ = peer.read()
        if reply.get("request") == number:
            if reply.get("type") != "ack":
                raise AssertionError(reply)
            return reply


class CheckpointDestination(unittest.TestCase):
    def test_save_writes_only_on_selected_server(self):
        with Owner(network=True) as first, Owner(network=True) as selected:
            remote = Peer(json.loads(selected.descriptor.read_text()), network=True)
            try:
                info = request(remote, 1, "checkpoint_info")
                self.assertGreater(len(info["preview"]["sessions"][0]["tabs"][0]["panes"]), 0)
                self.assertEqual(info["manual"], [])
                saved = request(remote, 2, "checkpoint_save", shown=[])
                path = Path(saved["receipt"]["path"]).resolve()
                self.assertTrue(path.is_relative_to(selected.path.resolve()), path)
                self.assertTrue(path.is_file())
                self.assertTrue(json.loads(path.read_text())["windows"])
                history = request(remote, 3, "checkpoint_info", history_only=True)
                self.assertEqual(Path(history["manual"][0]["path"]).resolve(), path)
                other = request(first.peer, 4, "checkpoint_info", history_only=True)
                self.assertEqual(other["manual"], [])
            finally:
                remote.socket.close()


if __name__ == "__main__":
    unittest.main()
