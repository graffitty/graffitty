"""The session owner shares layout areas and ignores frontend world metadata."""
import json
import os
from pathlib import Path
import tempfile
import unittest

from test_session_transfer import Peer, PrivateServer


class WorkspacePresentationTests(unittest.TestCase):
    def test_expand_restores_terminal_grid_and_original_split(self):
        with tempfile.TemporaryDirectory(prefix="gr-expand-") as tmp:
            directory = Path(tmp)
            env = {k: v for k, v in os.environ.items() if not k.startswith("GRAFFITTY_")}
            for kind in ("CONFIG", "STATE", "CACHE", "DATA"):
                env[f"XDG_{kind}_HOME"] = str(directory / kind.lower())
            with PrivateServer(env, directory, "/bin/sh") as owner:
                peer = Peer(json.loads(owner.descriptor.read_text())["local"])
                try:
                    source = peer.topology["panes"][0]["id"]
                    other = peer.action("create", source, kind="pane")["created"]

                    def apply(expanded):
                        state = peer.sync()["workspace_state"]
                        layout = dict(state["layout"]["tabs"][str(source)], enabled=True, expanded=expanded, focused=f"t{source}")
                        result = peer.action("workspace_edit", expected_revision=state["revision"],
                            edit=dict(op="tab", tab=source, layout=layout, settings=None))
                        self.assertEqual(result["type"], "ack", result)
                        topology = peer.sync()
                        saved = topology["workspace_state"]["layout"]["tabs"][str(source)]
                        self.assertEqual(saved["expanded"], expanded)
                        return {p["id"]: (p["columns"], p["rows"], p["font_metrics"]) for p in topology["panes"]}, saved["tiles"]

                    before, splits = apply(None)
                    full, during = apply(f"t{source}")
                    self.assertGreater(full[source][0], before[source][0])
                    self.assertEqual(full[source][2], before[source][2])
                    self.assertEqual(full[other], before[other])
                    self.assertEqual(during, splits)
                    for op, name in (("session_new", "away"), ("session_switch", peer.workspace)):
                        result = peer.action(op, name=name)
                        self.assertNotEqual(result["type"], "error", result)
                        peer.sync()
                    returned = peer.topology["workspace_state"]["layout"]["tabs"][str(source)]
                    self.assertEqual(returned["expanded"], f"t{source}")
                    self.assertEqual(returned["focused"], f"t{source}")
                    self.assertEqual(returned["tiles"], splits)
                    self.assertEqual({p["id"]: (p["columns"], p["rows"], p["font_metrics"])
                                      for p in peer.topology["panes"]}, full)
                    self.assertEqual(apply(None), (before, splits))
                    apply(f"t{source}")
                    state = peer.sync()["workspace_state"]
                    # A focus-only edit must clear the old expansion on every client.
                    layout = dict(state["layout"]["tabs"][str(source)], focused=f"t{other}")
                    result = peer.action("workspace_edit", expected_revision=state["revision"],
                        edit=dict(op="tab", tab=source, layout=layout, settings=None))
                    self.assertEqual(result["type"], "ack", result)
                    topology = peer.sync()
                    self.assertIsNone(topology["workspace_state"]["layout"]["tabs"][str(source)]["expanded"])
                    for pane in topology["panes"]:
                        self.assertEqual(pane["columns"], before[pane["id"]][0])
                finally:
                    peer.socket.close()

    def test_tabs_share_layout_without_storing_world_choices(self):
        with tempfile.TemporaryDirectory(prefix="gr-tab-world-") as tmp:
            directory = Path(tmp)
            env = {k: v for k, v in os.environ.items() if not k.startswith(("GRAFFITTY_",))}
            for kind in ("CONFIG", "STATE", "CACHE", "DATA"):
                env[f"XDG_{kind}_HOME"] = str(directory / kind.lower())
            with PrivateServer(env, directory, "/bin/sh") as owner:
                peer = Peer(json.loads(owner.descriptor.read_text())["local"])
                try:
                    source = peer.topology["panes"][0]["id"]
                    state = peer.sync()["workspace_state"]
                    settings = dict(state["tabs"][str(source)], area=[0, 34, 1600, 966])
                    # Frontend-only metadata has no meaning in the session owner.
                    presentation = dict(settings, world="bistro")
                    edited = peer.action("workspace_edit", expected_revision=state["revision"],
                        edit=dict(op="tab", tab=source, layout=state["layout"]["tabs"][str(source)], settings=presentation))
                    self.assertEqual(edited["type"], "ack", edited)
                    child = peer.action("create", source, kind="tab")["created"]
                    split = peer.action("create", child, kind="pane")["created"]
                    grandchild = peer.action("create", split, kind="tab")["created"]
                    topology = peer.sync()
                    state = topology["workspace_state"]
                    for tab in (source, child, grandchild):
                        self.assertEqual(state["tabs"][str(tab)], settings)
                    for tab in topology["tabs"]:
                        self.assertNotIn("plugin", tab)
                        self.assertNotIn("world", tab)
                        self.assertNotIn("layout", tab)
                        self.assertNotIn("area", tab)
                    self.assertEqual(len(state["layout"]["tabs"][str(child)]["windows"]), 2)
                    resized = dict(settings, area=[0, 34, 1000, 666])
                    self.assertEqual(peer.action("workspace_edit", expected_revision=state["revision"],
                        edit=dict(op="tab", tab=source, layout=state["layout"]["tabs"][str(source)], settings=resized))["type"], "ack")
                    resized_child = peer.action("create", source, kind="tab")["created"]
                    state = peer.sync()["workspace_state"]
                    self.assertEqual(state["tabs"][str(resized_child)], resized)
                    self.assertEqual(state["tabs"][str(child)], settings)
                finally:
                    peer.socket.close()


if __name__ == "__main__":
    unittest.main()
