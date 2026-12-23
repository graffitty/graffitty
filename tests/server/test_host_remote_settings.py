"""Exercise the host settings dialog against a private owner and encrypted clients."""
from contextlib import ExitStack
import json
import socket
import time
import unittest

from test_session_transfer import Peer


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
