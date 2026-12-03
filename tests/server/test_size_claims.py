"""Two frontends on one workspace: the latest claim sizes the shared main area,
unless the owner is still using it."""
import json
import os
from pathlib import Path
import sys
import tempfile
import time
import unittest

ROOT = Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT / d) for d in ("tests/support",)]
from e2e_server import PrivateServer
from private_session_e2e import PrivateClient


def tab_role(message):
    return message["tabs"][0].get("size_owner")


class SizeClaimTests(unittest.TestCase):
    def test_latest_claim_wins_and_a_departure_hands_nothing_over(self):
        with tempfile.TemporaryDirectory(prefix="gr-size-claims-") as tmp:
            directory = Path(tmp).resolve()
            env = {k: v for k, v in os.environ.items() if not k.startswith(("GRAFFITTY_", "CODEX_"))}
            for kind in ("CONFIG", "STATE", "CACHE", "DATA"):
                env[f"XDG_{kind}_HOME"] = str(directory / kind.lower())
            with PrivateServer(env, directory, "pwsh.exe" if os.name == "nt" else "/bin/sh") as owner:
                local = json.loads(owner.descriptor.read_text())["local"]
                desktop = PrivateClient(local, "main")
                desktop.action("create", -1, kind="tab")
                desktop.until(lambda m: m.get("type") == "topology" and m["tabs"])
                phone = PrivateClient(local, "main")
                try:
                    tab = phone.topology["tabs"][0]["id"]
                    self.assertEqual(tab_role(phone.topology), "none")

                    def claim(peer, area, claim=True):
                        state = peer.action("workspace_get")["workspace_state"]
                        edit = {"op": "tab", "tab": tab, "layout": state["layout"]["tabs"][str(tab)], "settings": {"area": area}}
                        reply = peer.action("workspace_edit", expected_revision=state["revision"], edit=edit, claim=claim)
                        self.assertEqual(reply["type"], "ack", reply)

                    def synced(peer):
                        self.assertEqual(peer.action("sync")["type"], "ack")
                        return peer.topology

                    def seen(peer, role, area):
                        return peer.until(lambda m: m.get("type") == "topology" and tab_role(m) == role
                                          and m["workspace_state"]["tabs"][str(tab)]["area"] == area)

                    narrow, wide = [0, 34, 412, 846], [0, 34, 1440, 866]
                    focus = "t" + str(phone.topology["panes"][0]["id"])
                    for peer in (desktop, phone):
                        self.assertEqual(peer.action("main_view", tab=tab, pane=focus)["type"], "ack")
                    claim(phone, narrow)
                    narrow_columns = seen(phone, "self", narrow)["panes"][0]["columns"]
                    seen(desktop, "other", narrow)
                    claim(desktop, wide)
                    wide_columns = seen(desktop, "self", wide)["panes"][0]["columns"]
                    seen(phone, "other", wide)
                    self.assertGreater(wide_columns, narrow_columns, "The owner PTY follows the claimed area")
                    # A background window may have queued both operations before losing ownership.
                    self.assertEqual(phone.action("main_view", tab=None)["type"], "ack")
                    claim(phone, narrow, claim=False)
                    pane = desktop.topology["panes"][0]["id"]
                    self.assertEqual(phone.action("resize_pixels", pane, width=200, height=120)["type"], "ack")
                    current = synced(phone)
                    with self.subTest("background layout"):
                        self.assertEqual(current["workspace_state"]["tabs"][str(tab)]["area"], wide)
                    with self.subTest("background PTY size"):
                        self.assertEqual(current["panes"][0]["columns"], wide_columns)
                    self.assertEqual(tab_role(current), "other")
                    self.assertEqual(phone.action("main_view", tab=tab, pane=focus)["type"], "ack")
                    # Pane edits remain shared even from a window that does not own the area.
                    state = phone.action("workspace_get")["workspace_state"]
                    original_layout = state["layout"]["tabs"][str(tab)]
                    floating = dict(original_layout, enabled=False, windows=[
                        dict(window, rect=[40, 60, 640, 420]) for window in original_layout["windows"]
                    ])
                    for layout in (floating, original_layout):
                        reply = phone.action("workspace_edit", expected_revision=state["revision"],
                                             edit={"op": "tab", "tab": tab, "layout": layout, "settings": {"area": narrow}})
                        self.assertEqual(reply["type"], "ack", reply)
                        state = reply["workspace_state"]
                        self.assertEqual(state["tabs"][str(tab)]["area"], wide)
                        if layout is floating:
                            self.assertEqual(state["layout"]["tabs"][str(tab)]["windows"][0]["rect"], [40, 60, 640, 420])
                            grid = synced(phone)["panes"][0]
                            left, _, right, _ = grid["content_insets"]
                            self.assertEqual(grid["columns"], (640 - left - right) // grid["font_metrics"]["width"])
                            # The owner can preview a floating resize in Overview without fitting Main.
                            desktop.action("main_view", tab=tab, pane="")
                            claim(desktop, narrow, claim=False)
                            desktop.action("resize_pixels", pane, width=800, height=400)
                            overview = synced(desktop)
                            self.assertEqual(overview["workspace_state"]["tabs"][str(tab)]["area"], wide)
                            self.assertEqual(overview["panes"][0]["columns"], 800 // grid["font_metrics"]["width"])
                            # Once the same owner hides, neither late packet can change geometry.
                            desktop.action("main_view", tab=None)
                            claim(desktop, narrow, claim=False)
                            desktop.action("resize_pixels", pane, width=400, height=300)
                            hidden = synced(desktop)
                            self.assertEqual(hidden["workspace_state"]["tabs"][str(tab)]["area"], wide)
                            self.assertEqual(hidden["panes"][0]["columns"], 800 // grid["font_metrics"]["width"])
                            desktop.action("main_view", tab=tab, pane=focus)
                    # The latest input wins even while the desktop focuses another pane.
                    split = desktop.action("create", phone.topology["panes"][0]["id"], kind="pane")
                    other = "t" + str(split["created"])
                    desktop.action("main_view", tab=tab, pane=other)
                    claim(phone, narrow)
                    seen(phone, "self", narrow)
                    seen(desktop, "other", narrow)
                    # Overview cannot fit; the area stays with the phone.
                    desktop.action("main_view", tab=tab, pane="")
                    claim(desktop, wide)
                    state = desktop.action("workspace_get")["workspace_state"]
                    self.assertEqual(state["tabs"][str(tab)]["area"], narrow)
                    desktop.action("main_view", tab=tab, pane=other)
                    claim(desktop, wide)
                    seen(phone, "other", wide)
                    # Terminal input alone does not hold; the owner's reported window input does.
                    self.assertEqual(desktop.action("text", int(other[1:]), text=" ")["type"], "ack")
                    claim(phone, narrow)
                    seen(phone, "self", narrow)
                    claim(desktop, wide)
                    seen(desktop, "self", wide)
                    self.assertEqual(desktop.action("main_view", tab=tab, pane=other, active=True)["type"], "ack")
                    claim(phone, narrow)
                    state = phone.action("workspace_get")["workspace_state"]
                    self.assertEqual(state["tabs"][str(tab)]["area"], wide, "An active owner keeps its area")
                    time.sleep(3.2)
                    claim(phone, narrow)
                    seen(phone, "self", narrow)
                    claim(desktop, wide)
                    seen(phone, "other", wide)
                    wide_columns = seen(desktop, "self", wide)["panes"][0]["columns"]
                    desktop.socket.close()
                    after = seen(phone, "none", wide)
                    self.assertEqual(after["panes"][0]["columns"], wide_columns, "A departure leaves the area as it was")
                finally:
                    phone.socket.close()
                    try: desktop.socket.close()
                    except OSError: pass


if __name__ == "__main__":
    unittest.main()
