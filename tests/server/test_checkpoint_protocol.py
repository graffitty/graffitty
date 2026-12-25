"""Checkpoint requests between two connected servers: each server saves,
lists and restores only its own history, and refused requests write nothing.

Run after cargo build -p graffitty-cli, from tests/server:

    GRAFFITTY_SCENE_EVIDENCE=/tmp/<new folder> \
      uv run --no-project --with websocket-client python -m unittest test_checkpoint_protocol

Set GRAFFITTY_TEST_SERVER to select another gft binary.
"""

import json
import os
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
                self.assertEqual(len(info["preview"]["sessions"]), 1)
                self.assertGreater(len(info["preview"]["sessions"][0]["tabs"][0]["panes"]), 0)
                for args in ({"name": "x" * 81}, {"name": "a\nb"}, {"name": 3}, {"sessions": []},
                             {"sessions": ["$999"]}, {"sessions": [info["preview"]["sessions"][0]["id"]] * 2}):
                    with self.subTest(save=str(args)[:60]):
                        self.assertRefused(requests("checkpoint_save", shown=[], **args), "invalid_params")
                self.assertEqual(history(requests), [])
                # The connection still serves a valid save afterwards.
                saved = requests.ok("checkpoint_save", shown=[])["receipt"]["path"]
                self.assertEqual(history(requests), [saved])
            finally:
                requests.close()

    def test_a_named_save_and_a_restore_hold_only_the_chosen_sessions(self):
        with Owner(network=True) as owner:
            requests = Requests(owner)
            try:
                kept = requests.ok("session_new", name="kept")
                self.assertTrue(kept)
                requests.ok("session_new", name="dropped")
                preview = requests.ok("checkpoint_info")["preview"]
                self.assertIsNone(preview["name"])
                ids = {session["name"]: session["id"] for session in preview["sessions"]}
                self.assertEqual(len(ids), 3, preview)
                self.assertEqual(list(ids)[1:], ["kept", "dropped"], "Oldest first, as the session list")
                first = next(id for name, id in ids.items() if name not in ("kept", "dropped"))

                path = requests.ok("checkpoint_save", shown=[], name="  Before the upgrade ",
                                   sessions=[ids["kept"], first])["receipt"]["path"]
                entry = requests.ok("checkpoint_info", history_only=True)["manual"][0]
                self.assertEqual((entry["path"], entry["name"], entry["windows"]), (path, "Before the upgrade", 2))
                files = sorted(p.name for p in Path(path).parent.iterdir())
                saved = requests.ok("checkpoint_preview", tag="manual", path=path)["preview"]
                self.assertEqual(saved["name"], "Before the upgrade")
                self.assertEqual({session["id"] for session in saved["sessions"]}, {ids["kept"], first})
                by_id = {session["id"]: session for session in preview["sessions"]}
                for session in saved["sessions"]:
                    self.assertEqual(session, by_id[session["id"]], "The saved preview is the one shown before saving")
                self.assertEqual(sorted(p.name for p in Path(path).parent.iterdir()), files, "A preview writes nothing")

                newer = requests.ok("checkpoint_save", shown=[])["receipt"]["path"]
                before, was = json.loads(Path(path).read_text()), requests.ok("checkpoint_info", history_only=True)["manual"]
                for typed, name in (("  --tag auto ", "--tag auto"), ("Avant l’été", "Avant l’été"), (" ", None)):
                    renamed = requests.ok("checkpoint_rename", tag="manual", path=path, name=typed)["entry"]
                    self.assertEqual(renamed, {**entry, "name": name})
                    self.assertEqual(requests.ok("checkpoint_info", history_only=True)["manual"], [was[0], renamed])
                    self.assertEqual(json.loads(Path(path).read_text()),
                                     {**{k: v for k, v in before.items() if k != "name"}, **({"name": name} if name else {})})
                    if os.name != "nt":
                        self.assertEqual(Path(path).stat().st_mode & 0o777, 0o600)
                for bad in (None, 3, "a\nb", "x" * 81):
                    self.assertRefused(requests("checkpoint_rename", tag="manual", path=path, name=bad), "invalid_params")
                self.assertRefused(requests("checkpoint_rename", tag="auto", path=path, name="x"), "not_found")
                self.assertRefused(requests("checkpoint_rename", tag="manual", path="/etc/passwd", name="x"), "not_found")
                Path(newer).unlink()
                self.assertRefused(requests("checkpoint_rename", tag="manual", path=newer, name="x"), "not_found")
                self.assertFalse(Path(newer).exists(), "A pruned entry is not written again")

                self.assertRefused(requests("checkpoint_preview", tag="auto", path=path), "not_found")
                self.assertRefused(requests("checkpoint_preview", tag="manual", path="/etc/passwd"), "not_found")
                self.assertRefused(requests("checkpoint_restore", tag="manual", path=path, sessions=[ids["dropped"]]),
                                   "invalid_params")
                self.assertRefused(requests("checkpoint_restore", tag="manual", path=path, sessions=[]), "invalid_params")

                document = requests.ok("checkpoint_restore", tag="manual", path=path, sessions=[ids["kept"]])["document"]
                self.assertEqual([window["workspace"] for window in document["windows"]], [ids["kept"]])
                index = [session["id"] for session in saved["sessions"]].index(ids["kept"])
                self.assertEqual(document["source_windows"], [index])
                self.assertEqual(sorted(p.name for p in Path(path).parent.iterdir()), files)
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
