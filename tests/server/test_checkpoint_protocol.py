"""Checkpoint requests between two connected servers: each server saves,
lists and restores only its own history, and refused requests write nothing.

Run after cargo build -p graffitty-cli, from tests/server:

    GRAFFITTY_SCENE_EVIDENCE=/tmp/<new folder> \
      uv run --no-project --with websocket-client python -m unittest test_checkpoint_protocol

Set GRAFFITTY_TEST_SERVER to select another gft binary.
"""

import json
from pathlib import Path
import unittest

from test_terminal_scene import Owner, Peer


class Requests:
    """Numbered requests on one remote connection."""

    def __init__(self, owner):
        self.peer = Peer(json.loads(owner.descriptor.read_text()), network=True)
        self.number = 0

    def __call__(self, kind, **args):
        self.number += 1
        self.peer.send(type=kind, request=self.number, **args)
        while True:
            reply, _ = self.peer.read()
            if reply.get("request") == self.number:
                return reply

    def ok(self, kind, **args):
        reply = self(kind, **args)
        if reply.get("type") != "ack":
            raise AssertionError(reply)
        return reply

    def close(self):
        self.peer.socket.close()


def history(requests, tag="manual"):
    return [entry["path"] for entry in requests.ok("checkpoint_info", history_only=True)[tag]]


class CheckpointProtocol(unittest.TestCase):
    def assertRefused(self, reply, code):
        self.assertEqual(reply.get("type"), "error", reply)
        self.assertEqual(reply["error"]["code"], code, reply)
        self.assertEqual(reply["message"], reply["error"]["message"], reply)

    def test_each_server_restores_only_its_own_history(self):
        with Owner(network=True) as first, Owner(network=True) as second:
            a, b = Requests(first), Requests(second)
            try:
                path_a = a.ok("checkpoint_save", shown=[])["receipt"]["path"]
                path_b = b.ok("checkpoint_save", shown=[])["receipt"]["path"]
                self.assertTrue(Path(path_a).resolve().is_relative_to(first.path.resolve()), path_a)
                self.assertTrue(Path(path_b).resolve().is_relative_to(second.path.resolve()), path_b)
                self.assertEqual(history(a), [path_a])
                self.assertEqual(history(b), [path_b])

                # Another server's file, or the right file under the wrong tag, is not in this history.
                self.assertRefused(b("checkpoint_restore", tag="manual", path=path_a), "not_found")
                self.assertRefused(a("checkpoint_restore", tag="manual", path=path_b), "not_found")
                self.assertRefused(a("checkpoint_restore", tag="auto", path=path_a), "not_found")
                self.assertRefused(a("checkpoint_restore", tag="manual", path="/etc/passwd"), "not_found")

                restored = a.ok("checkpoint_restore", tag="manual", path=path_a)
                document = restored["document"]
                self.assertNotIn("receipt", document)
                saved = json.loads(Path(path_a).read_text())
                self.assertEqual(len(document["windows"]), len(saved["windows"]))
                self.assertGreater(len(document["windows"]), 0)
                # A remote restore prepares in a scratch folder and removes it.
                leftovers = [p.name for p in Path(path_a).parent.iterdir() if p.name.startswith("restore-")]
                self.assertEqual(leftovers, [])
                # Restoring and refusals change neither history.
                self.assertEqual(history(a), [path_a])
                self.assertEqual(history(b), [path_b])
            finally:
                a.close()
                b.close()

    def test_refused_requests_write_nothing(self):
        with Owner(network=True) as owner:
            requests = Requests(owner)
            try:
                self.assertRefused(requests("checkpoint_info", history_only="yes"), "invalid_params")
                for shown in (
                    [{"tabs": [1]}] * 65,
                    [{"tabs": [1], "mode": 5}],
                    [{"tabs": [1], "plugin": "p" * 101}],
                    [{"tabs": [1], "position": [0]}],
                    [{"active": 1}],
                    {"tabs": [1]},
                ):
                    with self.subTest(shown=str(shown)[:60]):
                        self.assertRefused(requests("checkpoint_save", shown=shown), "invalid_params")
                for args in ({"tag": "other", "path": "/x"}, {"tag": "manual", "path": ""}, {"tag": "manual"}):
                    with self.subTest(restore=args):
                        self.assertRefused(requests("checkpoint_restore", **args), "invalid_params")
                info = requests.ok("checkpoint_info")
                self.assertEqual((info["manual"], info["auto"]), ([], []))
                self.assertGreater(info["preview"]["panes"], 0)
                # The connection still serves a valid save afterwards.
                saved = requests.ok("checkpoint_save", shown=[])["receipt"]["path"]
                self.assertEqual(history(requests), [saved])
            finally:
                requests.close()

    def test_a_stopped_server_leaves_the_other_one_saving(self):
        with Owner(network=True) as first, Owner(network=True) as second:
            a, b = Requests(first), Requests(second)
            try:
                path_b = b.ok("checkpoint_save", shown=[])["receipt"]["path"]
                second.process.terminate()
                second.process.wait(timeout=10)
                with self.assertRaises(Exception):
                    b("checkpoint_save", shown=[])
                path_a = a.ok("checkpoint_save", shown=[])["receipt"]["path"]
                self.assertEqual(history(a), [path_a])
                saved_b = sorted(p.name for p in Path(path_b).parent.glob("checkpoint-*.json"))
                self.assertEqual(saved_b, [Path(path_b).name], "The stopped server's history changed")
            finally:
                a.close()
                b.close()


if __name__ == "__main__":
    unittest.main()
