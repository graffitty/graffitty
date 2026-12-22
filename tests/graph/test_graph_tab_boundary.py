# /// script
# dependencies = ["websocket-client"]
# ///
"""Real owner requests: tabs bound graph authority and connected-group transfers."""
import json
import os
import shutil
import subprocess
from pathlib import Path
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT / d) for d in ("tests/server", "tests/support")]
from e2e_server import PrivateServer
from test_session_transfer import Peer


class GraphTabBoundaryTests(unittest.TestCase):
    def test_subtab_drop_rejects_stale_revision_and_accepts_current_or_legacy_request(self):
        with tempfile.TemporaryDirectory(prefix="gft-subtab-drop-") as folder:
            directory = Path(folder)
            env = {k: v for k, v in os.environ.items() if not k.startswith("GRAFFITTY_")}
            for kind in ("CONFIG", "STATE", "CACHE", "DATA"):
                env[f"XDG_{kind}_HOME"] = str(directory / kind.lower())
            with PrivateServer(env, directory, "/bin/sh") as owner:
                peer = Peer(json.loads(owner.descriptor.read_text())["local"], "drop", new=True)
                try:
                    first = peer.topology["panes"][0]
                    second = peer.action("create", first["id"], kind="pane")["created"]
                    companion = peer.action("create", second, kind="pane")["created"]
                    for pane in (second, companion):
                        self.assertNotIn("error", peer.action("rpc", pane, method="agent.event", params={
                            "provider": "adapter", "event": "SessionStart"}))
                        self.assertNotIn("error", peer.action("rpc", pane, method="agent.register", params={
                            "name": "Test", "inputs": [{"id": "in"}], "outputs": [{"id": "out"}]}))
                    link = peer.action("rpc", second, method="graph.connect", params={
                        "from": f"t{second}", "to": f"t{companion}", "from_port": "out", "to_port": "in"})
                    self.assertNotIn("error", link)
                    state = peer.action("workspace_get")["workspace_state"]
                    reply = peer.action("workspace_edit", expected_revision=state["revision"], edit={
                        "op": "subtab_positions", "previous": [], "positions": [[0, 0, 800, 600], [800, 0, 800, 600]]})
                    self.assertEqual(reply["type"], "ack", reply)
                    revision = peer.action("workspace_get")["workspace_state"]["revision"]
                    def drop(pane, **extra):
                        key = f"t{pane}"
                        return peer.action("regroup", pane=key, tab=first["tab"], subtab=2,
                            placement={"point": [100, 100], "area": [0, 0, 800, 600],
                                       "rectangles": {key: [50, 50, 100, 100]}, "restore_main": False}, **extra)
                    self.assertEqual(drop(second, expected_revision=revision - 1)["type"], "error")
                    after = peer.action("workspace_get")["workspace_state"]
                    self.assertEqual(after["revision"], revision)
                    accepted = drop(second, expected_revision=revision)
                    self.assertEqual(accepted["type"], "ack", accepted)
                    placed = {p["id"]: p["tab"] for p in peer.sync()["panes"]}
                    self.assertEqual(placed[companion], accepted["tab"])
                    self.assertEqual(placed[second], accepted["tab"])
                    self.assertNotEqual(placed[first["id"]], accepted["tab"])
                    legacy = drop(first["id"])
                    self.assertEqual(legacy["tab"], accepted["tab"], legacy)
                    self.assertEqual({p["tab"] for p in peer.sync()["panes"]}, {accepted["tab"]})
                finally:
                    peer.socket.close()

    def test_background_session_catalog_carries_connected_agents(self):
        with tempfile.TemporaryDirectory(prefix="gft-away-agents-") as folder:
            directory = Path(folder)
            env = {k: v for k, v in os.environ.items() if not k.startswith("GRAFFITTY_")}
            for kind in ("CONFIG", "STATE", "CACHE", "DATA"):
                env[f"XDG_{kind}_HOME"] = str(directory / kind.lower())
            with PrivateServer(env, directory, "/bin/sh") as owner:
                local = json.loads(owner.descriptor.read_text())["local"]
                source = Peer(local, "source", new=True)
                viewer = Peer(local, "viewer", new=True)
                try:
                    first = source.topology["panes"][0]["id"]
                    second = source.action("create", first, kind="pane")["created"]
                    for pane in (first, second):
                        reply = source.action("rpc", pane, method="agent.event", params={
                            "provider": "codex", "event": "SessionStart", "session_id": f"fixture-{pane}"})
                        self.assertNotIn("error", reply)
                    link = {"from": f"t{first}", "to": f"t{second}"}
                    reply = source.action("rpc", first, method="graph.connect", params={**link, "read": True})
                    self.assertNotIn("error", reply)
                    catalog_link = {**link, "kind": "graph"}
                    catalog = viewer.until(lambda m: m.get("type") == "session_list" and any(
                        catalog_link in session["agent_tree"]["edges"] for session in m["sessions"]))
                    session = next(s for s in catalog["sessions"] if catalog_link in s["agent_tree"]["edges"])
                    self.assertGreater(session["agent_tree"]["graph_revision"], 0)
                    self.assertEqual({n["key"] for n in session["agent_tree"]["nodes"] if n["kind"] == "agent"},
                                     set(link.values()))
                    child = source.action("rpc", first, method="terminal.run", params={
                        "command": r"printf '\033]2;Build logs\007'"})["result"]["pane"]
                    catalog = viewer.until(lambda message: message.get("type") == "session_list" and any(
                        node["key"] == child and node["title"] == "Build logs"
                        for descriptor in message["sessions"] for node in descriptor["agent_tree"]["nodes"]))
                    self.assertTrue(any(node["key"] == child and node["kind"] == "terminal"
                                        for descriptor in catalog["sessions"] for node in descriptor["agent_tree"]["nodes"]))
                    spawned = {"from": f"t{first}", "to": child, "kind": "spawned"}
                    self.assertTrue(any(spawned in entry["agent_tree"]["edges"] for entry in catalog["sessions"]))
                    prior_activity = next(agent["activity_revision"] for entry in catalog["sessions"]
                                          for agent in entry["agents"] if agent["pane"] == second)
                    self.assertLess(prior_activity, catalog["revision"])
                    source.action("close", second)
                    closed = viewer.until(lambda message: message.get("type") == "session_list"
                        and all(agent["pane"] != second for entry in message["sessions"] for agent in entry["agents"]))
                    self.assertGreater(closed["revision"], catalog["revision"])
                    remaining = next(entry["agent_tree"] for entry in closed["sessions"] if entry["id"] == session["id"])
                    self.assertGreater(remaining["graph_revision"], session["agent_tree"]["graph_revision"])
                    self.assertNotIn(catalog_link, remaining["edges"])
                    self.assertIn(spawned, remaining["edges"])
                    source.action("rpc", first, method="agent.event", params={
                        "provider":"codex", "event":"UserPromptSubmit", "session_id":f"fixture-{first}"})
                    source.sync()
                    active = next(node for node in source.topology["graph"]["nodes"] if node["node"] == f"t{first}")
                    self.assertGreater(active["activity_revision"], closed["revision"])
                finally:
                    viewer.socket.close()
                    source.socket.close()

    def test_reject_cross_tab_links_and_move_complete_component(self):
        with tempfile.TemporaryDirectory(prefix="gft-graph-tabs-") as folder:
            directory = Path(folder)
            env = {k: v for k, v in os.environ.items()
                   if not k.startswith(("GRAFFITTY_",))}
            for kind in ("CONFIG", "STATE", "CACHE", "DATA"):
                env[f"XDG_{kind}_HOME"] = str(directory / kind.lower())
            with PrivateServer(env, directory, "/bin/sh") as owner:
                peer = Peer(json.loads(owner.descriptor.read_text())["local"], "graph-tabs", new=True)
                try:
                    first = peer.topology["panes"][0]["id"]
                    second, third, unrelated = [peer.action("create", first, kind="pane")["created"] for _ in range(3)]
                    other = peer.action("create", kind="tab")["created"]
                    def rpc(pane, method, **params):
                        return peer.action("rpc", pane, method=method, params=params)
                    for pane in (first, second, third, unrelated, other):
                        self.assertNotIn("error", rpc(pane, "agent.event", provider="adapter", event="SessionStart"))
                        self.assertNotIn("error", rpc(pane, "agent.register", name="Test", inputs=[{"id": "in"}], outputs=[{"id": "out"}]))
                    def connect(a, b, **flags):
                        return rpc(first, "graph.connect", **{"from": f"t{a}", "to": f"t{b}", "from_port": "out", "to_port": "in", **flags})
                    before = rpc(first, "graph.list")["result"]
                    for a, b in ((first, other), (other, first), (second, other)):
                        rejected = connect(a, b)
                        self.assertIn("error", rejected, rejected)
                        self.assertIn("one tab", rejected["error"]["message"])
                    self.assertEqual(rpc(first, "graph.list")["result"]["edges"], before["edges"])
                    self.assertNotIn("error", connect(first, second))
                    self.assertNotIn("error", connect(third, second, muted=True))
                    self.assertNotIn("error", connect(third, first))  # cycle, reverse traversal
                    graph = rpc(first, "graph.list")["result"]["edges"]
                    state = peer.action("workspace_get")["workspace_state"]
                    source_tab = next(p["tab"] for p in peer.sync()["panes"] if p["id"] == first)
                    layout = state["layout"]["tabs"][str(source_tab)]
                    layout["enabled"] = False
                    for index, window in enumerate(layout["windows"]):
                        window["rect"] = [80.0 + index * 550, 120.0 + index * 90, 400.0, 300.0]
                    reply = peer.action("workspace_edit", expected_revision=state["revision"], edit=dict(op="tab", tab=source_tab, layout=layout))
                    self.assertEqual(reply["type"], "ack", reply)
                    before = peer.sync()
                    original = {p["id"]: p for p in before["panes"]}
                    # Reject bad targets without partially moving the graph.
                    self.assertEqual(peer.action("regroup", pane=f"t{second}", tab=999999)["type"], "error")
                    self.assertEqual({p["id"]: p["tab"] for p in peer.sync()["panes"]}, {p: v["tab"] for p, v in original.items()})
                    moved = peer.action("regroup", pane=f"t{second}", tab=other)
                    self.assertNotEqual(moved["type"], "error", moved)
                    panes = {p["id"]: p for p in peer.sync()["panes"]}
                    for pane in (first, second, third):
                        self.assertEqual(panes[pane]["tab"], other)
                        self.assertEqual(panes[pane]["pid"], original[pane]["pid"])
                        self.assertEqual(panes[pane]["rect"], original[pane]["rect"])
                    self.assertEqual(panes[unrelated]["tab"], original[unrelated]["tab"])
                    self.assertEqual(rpc(first, "graph.list")["result"]["edges"], graph)
                    self.assertIn("error", connect(first, unrelated))
                    # Moving into a new tab carries the same complete component.
                    new = peer.action("regroup", pane=f"t{third}")
                    self.assertNotEqual(new["type"], "error", new)
                    panes = {p["id"]: p for p in peer.sync()["panes"]}
                    self.assertEqual(len({panes[p]["tab"] for p in (first, second, third)}), 1)
                    self.assertNotEqual(panes[first]["tab"], other)
                    self.assertEqual(panes[other]["tab"], other)
                finally:
                    peer.socket.close()


class GraphGroupPreviewTests(unittest.TestCase):
    @unittest.skipUnless(shutil.which("godot"), "Godot is required for the real drag preview")
    def test_preview_and_drop_match_with_tiling_and_physics(self):
        with tempfile.TemporaryDirectory(prefix="gft-group-preview-") as folder:
            directory = Path(folder)
            env = {k: v for k, v in os.environ.items()
                   if not k.startswith(("GRAFFITTY_",))}
            for kind in ("CONFIG", "STATE", "CACHE", "DATA"):
                env[f"XDG_{kind}_HOME"] = str(directory / kind.lower())
            env["SHELL"] = "/bin/sh"
            with PrivateServer(env, directory, "/bin/sh") as owner:
                env["GRAFFITTY_BIN"] = str(owner.binary)
                result = subprocess.run(["godot", "--headless", "--path", str(ROOT / "frontends/godot/project"),
                    "--script", "tests/graph_group_transfer_smoke.gd", "--", "--shell=/bin/sh"],
                    env=env, capture_output=True, text=True, timeout=60)
                output = result.stdout + result.stderr
                self.assertEqual(result.returncode, 0, output)
                self.assertNotIn("SCRIPT ERROR", output)
                self.assertIn("GRAPH_GROUP_TRANSFER failures=[]", output)


if __name__ == "__main__":
    unittest.main()
