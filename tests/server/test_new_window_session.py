"""New Window opens a separate numbered session with one fresh terminal.

Godot (`TerminalApplication.open_session_window`) and GPUI
(`Desktop::create_window_session`, and the remote New Window path) send the
same pair over their own connection to the source session:
`create {kind: tab, session: <focused pane>}`, then `session_transfer {tab}`.
`application.open_window` without `fresh_session` runs that New Window action.

Run:
    cargo build -p graffitty-cli --bin gft
    python3 tests/server/test_new_window_session.py
"""

import json
import sys
import unittest
import uuid
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT / d) for d in ("tests/server", "tests/support", "tools")]
from e2e_server import PrivateServer
from test_session_transfer import (
    TEST_SHELL,
    Peer,
    _echo_command,
    _is_process_alive,
    _isolated_env,
    _short_temp_dir,
    _wait_history,
)


def _rpc(client, pane, method, **params):
    client.sequence += 1
    request = client.sequence
    client.send(dict(type="rpc", session=pane, method=method, params=params, request=request))
    return client.until(lambda m: m.get("request") == request)


class NewWindowSessionTests(unittest.TestCase):
    def test_new_window_opens_an_independent_session_and_leaves_the_source_intact(self):
        with _short_temp_dir("gft-nw-") as tmp:
            directory = Path(tmp)
            with PrivateServer(_isolated_env(directory), directory, TEST_SHELL) as owner:
                local = json.loads(owner.descriptor.read_text())["local"]
                clients = []

                def peer(*args, **kwargs):
                    value = Peer(local, *args, **kwargs)
                    clients.append(value)
                    return value

                try:
                    window = peer(new=True)
                    source = window.workspace
                    original = window.topology["panes"][0]
                    # A source worth cloning: two tabs, a second pane in the
                    # focused tab, a pinned tab title and scrollback.
                    for reply in (
                        window.action("create", kind="tab"),
                        window.action("create", original["id"], kind="pane"),
                        _rpc(window, original["id"], "tab.set_title", title="Source tab"),
                    ):
                        self.assertNotEqual(reply.get("type"), "error", reply)
                    marker = f"source-only-{uuid.uuid4().hex[:8]}"
                    self.assertEqual(
                        window.action("text", original["id"], text=_echo_command(marker))["type"],
                        "ack",
                    )
                    _wait_history(window, original["id"], marker)
                    before = window.sync()
                    source_pids = {p["id"]: p["pid"] for p in before["panes"]}
                    source_layouts = before["workspace_state"]["layout"]["tabs"]
                    source_tabs = [(t["id"], t["title"], t["pinned"]) for t in before["tabs"]]
                    source_nodes = sorted(n["pane"] for n in before["graph"]["nodes"])
                    self.assertEqual(len(source_pids), 3)
                    self.assertEqual(len(source_tabs), 2)
                    self.assertIn((original["tab"], "Source tab", True), source_tabs)

                    opened = []
                    for _ in range(2):
                        # Like the frontends: a connection of its own to the source.
                        requester = peer(source)
                        created = requester.action("create", original["id"], kind="tab")
                        self.assertNotEqual(created.get("type"), "error", created)
                        self.assertNotEqual(created["tab"], original["tab"])
                        moved = requester.action("session_transfer", tab=created["tab"])
                        self.assertNotEqual(moved.get("type"), "error", moved)
                        self.assertFalse(moved["source_empty"])
                        opened.append((created["created"], created["tab"], moved["workspace"]))

                    workspaces = [workspace for *_, workspace in opened]
                    self.assertEqual(len({source, *workspaces}), 3, workspaces)
                    for pane, tab, workspace in opened:
                        view = peer(workspace)
                        topology = view.topology
                        self.assertEqual(view.workspace, workspace)
                        self.assertEqual([p["id"] for p in topology["panes"]], [pane])
                        pid = topology["panes"][0]["pid"]
                        self.assertNotIn(pid, source_pids.values())
                        self.assertTrue(_is_process_alive(pid))
                        self.assertEqual([(t["id"], t["pinned"]) for t in topology["tabs"]], [(tab, False)])
                        layouts = topology["workspace_state"]["layout"]["tabs"]
                        self.assertEqual(list(layouts), [str(tab)])
                        self.assertEqual([w["key"] for w in layouts[str(tab)]["windows"]], [f"t{pane}"])
                        self.assertEqual([n["pane"] for n in topology["graph"]["nodes"]], [f"t{pane}"])
                        self.assertFalse(topology["graph"]["edges"])
                        # A fresh shell: none of the source's scrollback.
                        fresh = f"new-window-{uuid.uuid4().hex[:8]}"
                        self.assertEqual(view.action("text", pane, text=_echo_command(fresh))["type"], "ack")
                        self.assertNotIn(marker, _wait_history(view, pane, fresh))

                    after = window.sync()
                    self.assertEqual({p["id"]: p["pid"] for p in after["panes"]}, source_pids)
                    self.assertEqual(after["workspace_state"]["layout"]["tabs"], source_layouts)
                    self.assertEqual([(t["id"], t["title"], t["pinned"]) for t in after["tabs"]], source_tabs)
                    self.assertEqual(sorted(n["pane"] for n in after["graph"]["nodes"]), source_nodes)
                    listed = [s["id"] for s in window.available_sessions]
                    for workspace in workspaces:
                        self.assertIn(workspace, listed)
                    _wait_history(window, original["id"], marker)
                    self.assertIsNone(owner.process.poll())
                finally:
                    for client in clients:
                        client.socket.close()


if __name__ == "__main__":
    unittest.main()
