"""`layout_applied`: the owner acknowledges a client's `workspace_edit` on the
same ordered stream only after that client has the resized scene of every
terminal the edit resized. A client holding its last frame can release it on
that message alone."""
import json
import os
from pathlib import Path
import struct
import sys
import tempfile
import time
import unittest

ROOT = Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT / d) for d in ("tests/support",)]
from e2e_server import PrivateServer
from private_session_e2e import PrivateClient


def stream(client, stop):
    """Messages and committed terminal headers in arrival order, until `stop`."""
    pending = {}
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        kind, size = struct.unpack("<BI", client.read_exact(5))
        data = client.read_exact(size)
        if kind == 1:
            message = json.loads(data)
            client.track(message)
            yield ("message", message)
            if stop(message):
                return
        elif data[:4] == b"GRT2":
            length = struct.unpack("<I", data[4:8])[0]
            header = json.loads(data[8:8 + length])
            if header.get("type") == "terminal":
                scene = header["scene"]
                pending[header["session"]] = scene["offset"] + size
                if scene["commit"]:
                    yield ("terminal", header)
    raise AssertionError("layout_applied timeout")


class LayoutAppliedTests(unittest.TestCase):
    def test_ack_follows_the_resized_scene_and_names_the_edit(self):
        with tempfile.TemporaryDirectory(prefix="gr-layout-applied-") as tmp:
            directory = Path(tmp).resolve()
            env = {k: v for k, v in os.environ.items() if not k.startswith(("GRAFFITTY_", "CODEX_"))}
            for kind in ("CONFIG", "STATE", "CACHE", "DATA"):
                env[f"XDG_{kind}_HOME"] = str(directory / kind.lower())
            with PrivateServer(env, directory, "pwsh.exe" if os.name == "nt" else "/bin/sh") as owner:
                local = json.loads(owner.descriptor.read_text())["local"]
                client = PrivateClient(local, "main")
                client.action("create", -1, kind="tab")
                client.until(lambda m: m.get("type") == "topology" and m["tabs"] and m["panes"])
                tab = client.topology["tabs"][0]["id"]
                pane = client.topology["panes"][0]["id"]
                focus = "t" + str(pane)
                self.assertEqual(client.action("main_view", tab=tab, pane=focus)["type"], "ack")
                client.send(dict(type="subscribe", sessions=[pane]))
                client.terminal()

                def edit(area):
                    state = client.action("workspace_get")["workspace_state"]
                    client.sequence += 1
                    request = client.sequence
                    layout = state["layout"]["tabs"][str(tab)]
                    client.send(dict(type="workspace_edit", session=-1, request=request, claim=True,
                                     expected_revision=state["revision"],
                                     edit={"op": "tab", "tab": tab, "layout": layout, "settings": {"area": area}}))
                    return request, list(stream(client, lambda m: m.get("type") == "layout_applied" and m.get("edit") == request))

                # Resizing: reply, then the resized scene, then the acknowledgement.
                request, events = edit([0, 34, 1200, 800])
                kinds = [(kind, value.get("type")) for kind, value in events]
                reply = next(i for i, (_, value) in enumerate(events) if value.get("request") == request)
                self.assertEqual(events[reply][1]["type"], "ack", events[reply][1])
                columns = client.topology["panes"][0]["columns"]
                resized = [i for i, (kind, value) in enumerate(events)
                           if kind == "terminal" and value["session"] == pane and value["columns"] == columns]
                self.assertTrue(resized, kinds)
                applied = events[-1][1]
                self.assertEqual(applied, {"type": "layout_applied", "edit": request,
                                           "revision": events[reply][1]["workspace_state"]["revision"]})
                self.assertLess(reply, len(events) - 1)
                self.assertLess(resized[0], len(events) - 1, "The resized scene precedes the acknowledgement")

                # Nothing to resize: the acknowledgement follows the reply at once.
                request, events = edit([0, 34, 1200, 800])
                self.assertEqual(events[-1][1]["edit"], request)
                self.assertFalse([1 for kind, value in events if kind == "terminal" and value["session"] == pane
                                  and value["columns"] != columns])
                client.socket.close()


if __name__ == "__main__":
    unittest.main()
