"""Run inside a disposable mount with GRAFFITTY_STORAGE_TEST_MOUNT set.

For Linux use a private tmpfs with size=4m,nr_inodes=256,exec. The fixtures
live in this mount. The host filesystem is never a valid target.
"""
import errno
import json
import os
import shutil
import subprocess
from pathlib import Path
import tempfile
import time
import unittest
from unittest.mock import patch

from test_terminal_scene import Owner, Peer, SERVER


@unittest.skipUnless(os.environ.get("GRAFFITTY_STORAGE_TEST_MOUNT"), "requires a disposable small filesystem")
class StorageFullTests(unittest.TestCase):
    def exercise(self, inodes):
        mount = Path(os.environ["GRAFFITTY_STORAGE_TEST_MOUNT"]).resolve()
        self.assertTrue(mount.is_mount() and mount != Path("/"))
        capacity = shutil.disk_usage(mount).total
        self.assertLessEqual(capacity, 32 * 1024 * 1024)
        if inodes:
            if os.name == "nt":
                self.skipTest("Windows has no Unix inode limit")
            fs = os.statvfs(mount)
            self.assertTrue(0 < fs.f_files <= 1024)
        with tempfile.TemporaryDirectory(dir=mount) as work, patch.dict(os.environ, {"GRAFFITTY_SCENE_EVIDENCE": work}), Owner(network=True, checkpoint_interval=1) as owner:
            registry = owner.descriptor.with_suffix(".owner.json")
            peer = owner.peer
            def receive_until(predicate):
                deadline = time.monotonic() + 15
                while time.monotonic() < deadline:
                    message, _ = peer.read()
                    if predicate(message):
                        return message
                self.fail("server did not publish the expected state within 15 seconds")

            def title(text, request):
                peer.send(type="rpc", session=peer.id, method="tab.set_title", params={"title":text}, request=request)
                return receive_until(lambda m: m.get("request") == request)
            if os.name == "nt":
                # NTFS can still satisfy small metadata writes after reporting zero free bytes.
                # Require multiple clusters for both the recovery snapshot and checkpoint.
                peer.send(type="session_rename", name="$1", new_name="main" + "w" * 16384, request=88)
                renamed = receive_until(lambda m: m.get("request") == 88)
                self.assertEqual(renamed["type"], "ack", renamed)
            self.assertEqual(title("before", 100)["type"], "ack")
            peer.send(type="rpc", session=peer.id, method="session.capture", params={"layout": True}, request=90)
            message = receive_until(lambda m: m.get("request") == 90)
            checkpoint = owner.path / "input.json"
            checkpoint.write_text(json.dumps(message["result"]))
            peer.send(type="create", kind="tab", session=peer.id, request=89)
            extra = receive_until(lambda m: m.get("request") == 89)["created"]
            peer.send(type="subscribe", sessions=[peer.id, extra])
            ready = bytearray()
            while b"@@READY@@" not in ready:
                header, payload = peer.read()
                if header.get("type") == "terminal" and header["session"] == extra:
                    ready.extend(payload)
            self.assertEqual(title("before full", 91)["type"], "ack")
            old = registry.read_bytes()
            source = owner.path / "echo-terminal-output"
            source.write_bytes(b"@@STILLALIVE@@")
            network_source = owner.path / "echo-network-output"
            network_source.write_bytes(b"@@NETWORKALIVE@@")
            with tempfile.TemporaryDirectory(dir=work) as filler:
                try:
                    if inodes:
                        for i in range(fs.f_files + 1):
                            (Path(filler) / str(i)).touch()
                    else:
                        with (Path(filler) / "fill").open("wb", buffering=0) as sink:
                            block = bytes(512)
                            for _ in range(capacity // len(block) + 1):
                                sink.write(block)
                    self.fail("filesystem did not fill")
                except OSError as e:
                    self.assertEqual(e.errno, errno.ENOSPC)
                # A real child exit enters the event-loop save path with no RPC awaiting it.
                peer.send(type="text", session=extra, text="--exit--\n")
                receive_until(lambda m: m.get("type") == "topology"
                              and [pane["id"] for pane in m["panes"]] == [peer.id])
                failure = title("during", 101)
                self.assertIn("error", failure)
                self.assertEqual(failure["error"]["code"], "recovery_save_failed", failure)
                self.assertEqual(failure["error"]["result"]["title"], "during")
                self.assertEqual(registry.read_bytes(), old)
                if peer.storage.get("recovery") != "full":
                    receive_until(lambda m: peer.storage.get("recovery") == "full")
                peer.send(type="text", session=peer.id, text=str(source) + "\n")
                peer.until(b"@@STILLALIVE@@")
                peer.send(type="rpc", session=peer.id, method="session.capture", params={}, request=104)
                capture = receive_until(lambda m: m.get("request") == 104)
                self.assertIn("@@STILLALIVE@@", capture["result"]["text"])
                second = Peer(json.loads(owner.descriptor.read_text()), network=True)
                try:
                    self.assertEqual(second.id, peer.id)
                    self.assertEqual(second.storage["recovery"], "full")
                    second.send(type="text", session=second.id, text=str(network_source) + "\n")
                    second.until(b"@@NETWORKALIVE@@")
                finally:
                    second.socket.close()
                self.assertIsNone(owner.process.poll())
                if peer.storage.get("checkpoint") != "full":
                    receive_until(lambda m: peer.storage.get("checkpoint") == "full")
                child_env = {k: v for k, v in os.environ.items() if not k.startswith("GRAFFITTY_")}
                for kind in ("STATE", "CONFIG", "CACHE", "DATA"):
                    child_env[f"XDG_{kind}_HOME"] = str(owner.path / kind.lower())
                with (owner.path / "server.log").open("ab") as full_log:
                    descriptor = owner.path / "new.json"
                    child_env["GRAFFITTY_SERVER_DESCRIPTOR"] = str(descriptor)
                    child = subprocess.Popen([SERVER, "server", "--connection", descriptor,
                                              "--auth-file", owner.path / "auth.json"], env=child_env,
                                             stdout=full_log, stderr=full_log)
                    try:
                        deadline = time.monotonic() + 10
                        while child.poll() is None and not descriptor.exists() and time.monotonic() < deadline:
                            time.sleep(.025)
                        if os.name == "nt" and descriptor.exists():
                            # NTFS may fit a small descriptor in a resident file even at zero free bytes.
                            subprocess.run([SERVER, "server", "stop"], env=child_env, check=True,
                                           capture_output=True, timeout=15)
                            self.assertEqual(child.wait(timeout=10), 0)
                        else:
                            self.assertEqual(child.wait(timeout=1), 73)
                    finally:
                        if child.poll() is None:
                            child.kill()
                            child.wait(timeout=10)
                    helper = subprocess.run([SERVER, "checkpoint", "save", "--input", checkpoint],
                                            env=child_env, stdout=full_log, stderr=full_log, timeout=10)
                self.assertEqual(helper.returncode, 73, "a full error log must still report checkpoint storage failure")
            peer.send(type="storage_retry", request=102)
            receive_until(lambda m: m.get("type") == "storage_status" and not any(m["status"].values()))
            saved = json.loads(registry.read_bytes())
            self.assertIn("during", saved["tab_titles"].values())
            self.assertEqual([s["id"] for s in saved["sessions"]], [peer.id])

    def test_block_exhaustion(self):
        self.exercise(False)

    def test_inode_exhaustion(self):
        self.exercise(True)
