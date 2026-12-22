"""Real numbered-session allocation and atomic transfer of live PTYs."""

import json
import os
import sys
import shutil
import subprocess
import tempfile
import time
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT / d) for d in ("tests/support", "tools")]
from e2e_server import PrivateServer
from private_session_e2e import PrivateClient, local_socket

TEST_SHELL = "cmd.exe" if os.name == "nt" else "/bin/sh"


def _isolated_env(directory: Path) -> dict[str, str]:
    env = {
        k: v
        for k, v in os.environ.items()
        if not k.upper().startswith(("GRAFFITTY_", "GFT_"))
    }
    for kind in ("CONFIG", "STATE", "CACHE", "DATA"):
        env[f"XDG_{kind}_HOME"] = str(directory / kind.lower())
    return env


def _short_temp_dir(prefix: str):
    return tempfile.TemporaryDirectory(
        prefix=prefix,
        ignore_cleanup_errors=(os.name == "nt"),
    )


def _echo_command(marker: str) -> str:
    return f"echo {marker}\r\n" if os.name == "nt" else f"printf '{marker}\\n'\n"


def _wait_history(client, session_id: int, marker: str, timeout: float = 10.0) -> str:
    deadline = time.monotonic() + timeout
    last = ""
    while True:
        client.sequence += 1
        req = client.sequence
        client.send(dict(type="history", session=session_id, request=req))
        message = client.until(
            lambda m: (m.get("type") == "history" and m.get("session") == session_id)
            or m.get("request") == req
        )
        if message.get("type") == "history":
            last = message["text"]
            client.until(lambda m: m.get("request") == req)
            if marker in last:
                return last
        else:
            raise AssertionError(f"history failed for pane {session_id}: {message}")
        if time.monotonic() >= deadline:
            raise AssertionError(f"marker {marker!r} not found in history: {last!r}")
        time.sleep(0.05)


def _is_process_alive(pid: int) -> bool:
    if pid <= 0:
        return False
    if os.name != "nt":
        try:
            os.kill(pid, 0)
            return True
        except OSError:
            return False
    import ctypes
    from ctypes import wintypes

    # Read-only query: Python's os.kill(pid, 0) calls TerminateProcess on Windows.
    PROCESS_QUERY_LIMITED_INFORMATION = 0x1000
    STILL_ACTIVE = 259
    kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
    kernel32.OpenProcess.argtypes = [wintypes.DWORD, wintypes.BOOL, wintypes.DWORD]
    kernel32.OpenProcess.restype = wintypes.HANDLE
    kernel32.GetExitCodeProcess.argtypes = [wintypes.HANDLE, ctypes.POINTER(wintypes.DWORD)]
    kernel32.GetExitCodeProcess.restype = wintypes.BOOL
    kernel32.CloseHandle.argtypes = [wintypes.HANDLE]
    kernel32.CloseHandle.restype = wintypes.BOOL

    handle = kernel32.OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, False, pid)
    if not handle:
        return False
    try:
        code = wintypes.DWORD()
        if not kernel32.GetExitCodeProcess(handle, ctypes.byref(code)):
            return False
        return code.value == STILL_ACTIVE
    finally:
        kernel32.CloseHandle(handle)


class Peer(PrivateClient):
    def __init__(self, descriptor, workspace="main", new=False, fallback=False, timeout=5):
        self.timeout = timeout
        self.socket = local_socket(descriptor["url"], timeout=timeout)
        self.sequence = 0
        self.frames = []
        self.send(
            dict(
                type="auth_local",
                version=1,
                token=descriptor["token"],
                workspace=workspace,
                new_session=new,
                workspace_fallback=fallback,
                features=[],
            )
        )
        self.workspace = self.until(lambda m: m.get("type") == "ready")["workspace"]
        self.topology = self.until(lambda m: m.get("type") == "topology")

    def sync(self):
        self.sequence += 1
        self.send(dict(type="sync", request=self.sequence))
        while True:
            message = self.until(
                lambda m: (
                    m.get("type") == "topology" or m.get("request") == self.sequence
                )
            )
            if message.get("request") == self.sequence:
                break
            self.topology = message
        return self.topology


class Listener(Peer):
    """A peer that keeps every terminal notification it receives, in order."""

    def __init__(self, *args, **kwargs):
        self.notes = []
        super().__init__(*args, **kwargs)

    def track(self, message):
        super().track(message)
        if message.get("type") == "notification" and "body" in message:
            self.notes.append((message.get("session"), message["body"]))

    def bodies(self, session_id):
        return [body for session, body in self.notes if session == session_id]


def _notify_command(body: str) -> str:
    """OSC 9 from the shell: the typed line itself carries no escape."""
    return f"printf '\\033]9;{body}\\007'\n"


class SessionTransferTests(unittest.TestCase):
    @unittest.skipUnless(shutil.which("godot"), "Godot is unavailable")
    def test_sessions_panel_routes_live_tabs_and_cancels_hover_without_closing_sessions(self):
        from check_godot import failed
        with tempfile.TemporaryDirectory(prefix="gft-panel-") as tmp:
            directory = Path(tmp)
            env = {k: v for k, v in os.environ.items() if not k.startswith("GRAFFITTY_")}
            for kind in ("CONFIG", "STATE", "CACHE", "DATA"):
                env[f"XDG_{kind}_HOME"] = str(directory / kind.lower())
            with PrivateServer(env, directory, "/bin/sh"):
                result = subprocess.run([
                    "godot", "--headless", "--path", str(ROOT / "frontends/godot/project"),
                    "--script", "res://tests/session_panel_transfer_smoke.gd",
                ], env=env, capture_output=True, text=True, timeout=75)
                output = result.stdout + result.stderr
                self.assertFalse(failed(result.returncode, output), output)
                self.assertIn("SESSION_PANEL_TRANSFER_PASS", output)

    @unittest.skipUnless(shutil.which("godot"), "Godot is unavailable")
    def test_remote_sessions_panel_transfers_live_tabs_and_panes(self):
        from check_godot import failed
        from test_terminal_scene import Owner
        with Owner(network=True) as owner:
            env = {k: v for k, v in os.environ.items() if not k.startswith("GRAFFITTY_")}
            for kind in ("CONFIG", "STATE", "CACHE", "DATA"):
                env[f"XDG_{kind}_HOME"] = str(owner.path / "frontend" / kind.lower())
            env["GRAFFITTY_TEST_REMOTE_DESCRIPTOR"] = str(owner.descriptor)
            result = subprocess.run([
                "godot", "--headless", "--path", str(ROOT / "frontends/godot/project"),
                "--script", "res://tests/session_panel_transfer_smoke.gd",
            ], env=env, capture_output=True, text=True, timeout=75)
            output = result.stdout + result.stderr
            self.assertFalse(failed(result.returncode, output), output)
            self.assertIn("SESSION_PANEL_TRANSFER_PASS", output)

    def test_pane_drop_rejects_a_changed_source_before_moving_live_shells(self):
        with _short_temp_dir("gft-rejoin-") as tmp:
            directory = Path(tmp)
            with PrivateServer(_isolated_env(directory), directory, TEST_SHELL) as owner:
                local = json.loads(owner.descriptor.read_text())["local"]
                peer = Peer(local, new=True)
                try:
                    first = peer.topology["panes"][0]
                    pane = peer.action("create", first["id"], kind="pane")["created"]
                    key = f"t{pane}"

                    def members():
                        return {p["id"]: (p["tab"], p["pid"]) for p in peer.sync()["panes"]}

                    split = peer.action("regroup", pane=key, tab=None,
                                        expected_move={"tab": first["tab"], "panes": [key]})["tab"]
                    expected = {"tab": split, "panes": [key]}
                    other = peer.action("create", pane, kind="pane")["created"]
                    before = members()
                    self.assertEqual(before[other][0], split)
                    refused = peer.action("session_transfer", tab=split, expected_move=expected)
                    self.assertEqual(refused["type"], "error", refused)
                    self.assertEqual(members(), before)
                    for stale in ({"tab": first["tab"], "panes": [key]},
                                  {"tab": split, "panes": [key, key]}, None):
                        refused = peer.action("regroup", pane=key, tab=first["tab"],
                                              restore=True, expected_move=stale)
                        self.assertEqual(refused["type"], "error", refused)
                        self.assertEqual(members(), before)
                    restored = peer.action("regroup", pane=key, tab=first["tab"],
                                           restore=True, expected_move=expected)
                    self.assertNotEqual(restored["type"], "error", restored)
                    before[pane] = (first["tab"], before[pane][1])
                    self.assertEqual(members(), before)
                    accepted = peer.action("session_transfer", source=peer.workspace, tab=split,
                                           expected_move={"tab": split, "panes": [f"t{other}"]})
                    self.assertEqual(accepted["type"], "ack", accepted)
                    _, pid = before.pop(other)
                    self.assertEqual(members(), before)
                    self.assertTrue(_is_process_alive(pid))
                finally:
                    peer.socket.close()

    def test_rejected_transfer_can_rejoin_the_original_tab_without_replacing_shells(self):
        with _short_temp_dir("gft-rejoin-") as tmp:
            directory = Path(tmp)
            with PrivateServer(_isolated_env(directory), directory, TEST_SHELL) as owner:
                local = json.loads(owner.descriptor.read_text())["local"]
                peer = Peer(local, new=True)
                try:
                    first = peer.topology["panes"][0]
                    pane = peer.action("create", first["id"], kind="pane")["created"]
                    key = f"t{pane}"

                    def members():
                        return {p["id"]: (p["tab"], p["pid"]) for p in peer.sync()["panes"]}

                    before = members()
                    self.assertEqual(before[pane][0], first["tab"])
                    reply = peer.action("regroup", pane=key, tab=None)
                    self.assertNotEqual(reply["type"], "error", reply)
                    self.assertEqual((reply["pane"], reply["previous_tab"]), (key, first["tab"]))
                    separate = members()
                    split = separate[pane][0]
                    self.assertEqual(reply["tab"], split)
                    self.assertNotEqual(split, first["tab"])
                    refused = peer.action("session_transfer", tab=split, destination=peer.workspace)
                    self.assertEqual(refused["type"], "error")
                    self.assertEqual(members(), separate)
                    restored = peer.action("regroup", pane=key, tab=first["tab"], restore=True)
                    self.assertNotEqual(restored["type"], "error", restored)
                    self.assertEqual(members(), before)
                    for _, pid in before.values():
                        self.assertTrue(_is_process_alive(pid))
                finally:
                    peer.socket.close()

    def test_whole_tab_leaves_a_named_source_only_if_it_holds_the_tab(self):
        """A window previewing the destination moves a tab
        from the session it came from without switching back there."""
        with _short_temp_dir("gft-src-") as tmp:
            directory = Path(tmp)
            env = _isolated_env(directory)
            with PrivateServer(env, directory, TEST_SHELL) as owner:
                local = json.loads(owner.descriptor.read_text())["local"]
                clients = []
                try:
                    first = Peer(local, new=True)
                    clients.append(first)
                    second = Peer(local, new=True)
                    clients.append(second)
                    original = first.topology["panes"][0]
                    created = first.action("create", kind="tab")["created"]
                    before = {p["id"]: p for p in first.sync()["panes"]}
                    tab = before[created]["tab"]

                    def membership():
                        return ({p["id"] for p in first.sync()["panes"]},
                                {p["id"] for p in second.sync()["panes"]})
                    unchanged = membership()
                    # Denied: the default source is the attached session, a
                    # named source must hold the tab, and must exist and differ.
                    for params in (
                        dict(tab=tab, destination=second.workspace),
                        dict(tab=tab, destination=second.workspace, source=second.workspace),
                        dict(tab=tab, destination=second.workspace, source="missing"),
                        dict(tab=tab, destination=second.workspace, source=7),
                        dict(tab=tab, destination=first.workspace, source=first.workspace),
                    ):
                        reply = second.action("session_transfer", **params)
                        self.assertEqual(reply["type"], "error", params)
                    self.assertEqual(membership(), unchanged)

                    # The previewing window names the tab's own session.
                    result = second.action("session_transfer", tab=tab, destination=second.workspace,
                                           source=first.workspace)
                    self.assertNotEqual(result.get("type"), "error", result)
                    self.assertEqual(result["workspace"], second.workspace)
                    self.assertFalse(result["source_empty"])
                    received = {p["id"]: p for p in second.sync()["panes"]}
                    self.assertIn(created, received)
                    self.assertEqual(received[created]["pid"], before[created]["pid"])
                    self.assertEqual([p["id"] for p in first.sync()["panes"]], [original["id"]])
                    # The tab has left: naming its old session is now refused.
                    stale = second.action("session_transfer", tab=tab, destination=second.workspace,
                                          source=first.workspace)
                    self.assertEqual(stale["type"], "error")
                    self.assertIsNone(owner.process.poll())
                finally:
                    for client in clients:
                        client.socket.close()

    def test_network_transfer_creates_listed_session_and_preserves_processes(self):
        from test_terminal_scene import Owner, Peer as NetworkPeer

        with Owner(network=True) as owner:
            descriptor = json.loads(owner.descriptor.read_text())
            remote = NetworkPeer(descriptor, network=True)
            clients = []
            sequence = 0

            def action(action_type, **params):
                nonlocal sequence
                sequence += 1
                remote.send(type=action_type, request=sequence, **params)
                while True:
                    message, _ = remote.read()
                    if message.get("request") == sequence:
                        return message

            try:
                source = Peer(descriptor["local"])
                clients.append(source)
                original = source.topology["panes"][0]
                created = action("create", kind="tab")["created"]
                before = source.sync()
                moved_pane = next(p for p in before["panes"] if p["id"] == created)
                # The network path retains source/destination validation.
                self.assertEqual(action("session_transfer", tab=original["tab"],
                                        destination="missing")["type"], "error")
                result = action("session_transfer", tab=moved_pane["tab"])
                self.assertNotEqual(result.get("type"), "error", result)
                self.assertNotEqual(result["workspace"], source.workspace)
                moved = Peer(descriptor["local"], result["workspace"])
                clients.append(moved)
                self.assertEqual([(p["id"], p["pid"]) for p in moved.topology["panes"]],
                                 [(created, moved_pane["pid"])])
                topology = source.sync()
                self.assertEqual([p["id"] for p in topology["panes"]], [original["id"]])
                self.assertIn(result["workspace"], [s["id"] for s in source.available_sessions])
                self.assertEqual(action("session_transfer", tab=moved_pane["tab"])["type"], "error")
                # The new session is attachable over the same network connection.
                self.assertNotEqual(action("session_switch", name=result["workspace"]).get("type"), "error")
                self.assertIsNone(owner.process.poll())
            finally:
                remote.socket.close()
                for client in clients:
                    client.socket.close()

    def test_only_a_subscribed_viewer_can_recognize_stale_paste_after_transfer(self):
        with _short_temp_dir("gft-view-") as tmp:
            directory = Path(tmp)
            with PrivateServer(_isolated_env(directory), directory, TEST_SHELL) as owner:
                local = json.loads(owner.descriptor.read_text())["local"]
                mover = Peer(local, "source")
                viewer = Peer(local, "source")
                try:
                    pane = mover.topology["panes"][0]
                    target = pane["id"]
                    mover.action("create", kind="tab")
                    viewer.send(dict(type="subscribe", sessions=[target]))
                    viewer.sync()
                    moved = mover.action("session_transfer", tab=pane["tab"])
                    self.assertEqual(moved["type"], "ack", moved)
                    for client, action, code in (
                        (viewer, "paste", "pane_moved"),
                        (viewer, "text", "forbidden"),
                        (mover, "paste", "forbidden"),
                    ):
                        reply = client.action(action, target, text="never-deliver")
                        self.assertEqual(reply["error"]["code"], code, reply)
                    # A subscription issued after the move cannot grant the old view.
                    viewer.send(dict(type="subscribe", sessions=[target]))
                    reply = viewer.action("paste", target, text="never-deliver")
                    self.assertEqual(reply["error"]["code"], "forbidden", reply)
                finally:
                    viewer.socket.close()
                    mover.socket.close()

    def test_numbered_sessions_transfer_live_shells_and_reject_stale_targets(self):
        with _short_temp_dir("gft-st-") as tmp:
            directory = Path(tmp)
            env = _isolated_env(directory)
            with PrivateServer(env, directory, TEST_SHELL) as owner:
                local = json.loads(owner.descriptor.read_text())["local"]
                clients = []

                def peer(*args, **kwargs):
                    value = Peer(local, *args, **kwargs)
                    clients.append(value)
                    return value

                try:
                    first, second = peer(new=True), peer(new=True)
                    self.assertEqual((first.workspace, second.workspace), ("$1", "$2"))
                    original = first.topology["panes"][0]
                    other = second.topology["panes"][0]
                    created = first.action("create", kind="tab")["created"]
                    split = first.action("create", created, kind="pane")["created"]
                    before = first.sync()
                    panes = {p["id"]: p for p in before["panes"] if p["tab"] == created}
                    self.assertEqual(set(panes), {created, split})
                    marker = "transfer-retained-output"
                    self.assertEqual(
                        first.action("text", created, text=_echo_command(marker))["type"],
                        "ack",
                    )
                    # Foreign source, unknown destination and stale destination
                    # witnesses all fail before changing membership.
                    for client, params in (
                        (second, dict(tab=created)),
                        (first, dict(tab=created, destination="missing")),
                        (
                            first,
                            dict(tab=created, destination="2", destination_tab=created),
                        ),
                    ):
                        self.assertEqual(
                            client.action("session_transfer", **params)["type"], "error"
                        )
                    self.assertEqual(
                        {p["id"] for p in first.sync()["panes"]},
                        {original["id"], created, split},
                    )
                    layout = before["workspace_state"]["layout"]["tabs"][str(created)]
                    result = first.action("session_transfer", tab=created)
                    self.assertEqual(result["workspace"], "$3")
                    self.assertFalse(result["source_empty"])
                    moved = peer("3")
                    self.assertEqual(
                        moved.topology["workspace_state"]["layout"]["tabs"][
                            str(created)
                        ],
                        layout,
                    )
                    self.assertEqual(
                        {p["id"]: p["pid"] for p in moved.topology["panes"]},
                        {i: p["pid"] for i, p in panes.items()},
                    )
                    self.assertEqual(
                        [p["id"] for p in first.sync()["panes"]], [original["id"]]
                    )
                    _wait_history(moved, created, marker)
                    # The same tab can then join an existing numbered session.
                    result = moved.action(
                        "session_transfer",
                        tab=created,
                        destination="2",
                        destination_tab=other["tab"],
                    )
                    self.assertTrue(result["source_empty"])
                    self.assertEqual(
                        moved.until(lambda m: m.get("type") == "session_closed")[
                            "workspace"
                        ],
                        "$3",
                    )
                    received = second.sync()
                    self.assertEqual(
                        {p["id"] for p in received["panes"]},
                        {other["id"], created, split},
                    )
                    self.assertNotIn("$3", [s["id"] for s in second.available_sessions])
                    stale = first.action("text", created, text="should-not-route\n")
                    self.assertEqual(stale["type"], "error")
                    self.assertEqual(stale["message"], "Session is not in this workspace")
                    self.assertEqual(stale.get("error", {}).get("code"), "forbidden")
                    # Normal subsequent requests still work on both destination and source panes.
                    dest_marker = "post-transfer-dest-ok"
                    self.assertEqual(
                        second.action("text", created, text=_echo_command(dest_marker))["type"],
                        "ack",
                    )
                    _wait_history(second, created, dest_marker)
                    src_marker = "post-transfer-src-ok"
                    self.assertEqual(
                        first.action("text", original["id"], text=_echo_command(src_marker))["type"],
                        "ack",
                    )
                    _wait_history(first, original["id"], src_marker)
                    for pane in received["panes"]:
                        self.assertTrue(
                            _is_process_alive(pane["pid"]),
                            f"pane {pane['id']} pid {pane['pid']} is not running",
                        )
                        if pane["id"] in panes:
                            self.assertEqual(pane["pid"], panes[pane["id"]]["pid"])
                    # Explicit reattachment preserves a session; the next new
                    # window receives a new stable ID without reusing a deleted one.
                    attached = peer("2")
                    self.assertEqual(len(attached.topology["panes"]), 3)
                    self.assertEqual(peer(new=True).workspace, "$4")
                    self.assertIsNone(owner.process.poll())
                finally:
                    for client in clients:
                        client.socket.close()

    def test_a_destination_window_pulls_tabs_from_a_named_source(self):
        """Pull the last tab without leaving the destination or losing live panes."""
        with _short_temp_dir("gft-src-") as tmp:
            directory = Path(tmp)
            env = _isolated_env(directory)
            with PrivateServer(env, directory, TEST_SHELL) as owner:
                local = json.loads(owner.descriptor.read_text())["local"]
                clients = []

                def peer(*args, **kwargs):
                    value = Peer(local, *args, **kwargs)
                    clients.append(value)
                    return value

                try:
                    origin, dest, bystander = peer(new=True), peer(new=True), peer(new=True)
                    self.assertEqual(
                        (origin.workspace, dest.workspace, bystander.workspace), ("$1", "$2", "$3")
                    )
                    first = origin.topology["panes"][0]
                    own = dest.topology["panes"][0]
                    created = origin.action("create", kind="tab")["created"]
                    before = {p["id"]: p for p in origin.sync()["panes"]}
                    self.assertEqual(set(before), {first["id"], created})
                    marker = "named-source-retained-output"
                    self.assertEqual(
                        origin.action("text", created, text=_echo_command(marker))["type"], "ack"
                    )
                    _wait_history(origin, created, marker)

                    def memberships():
                        return (
                            {p["id"] for p in origin.sync()["panes"]},
                            {p["id"] for p in dest.sync()["panes"]},
                            {p["id"] for p in bystander.sync()["panes"]},
                        )

                    unchanged = memberships()
                    wrong = (
                        # The sender's own session: source and destination match.
                        (dict(source="$2"), "Source and destination sessions are identical"),
                        # A session that does not hold the tab.
                        (dict(source="$3"), "Tab is not in this session"),
                        # An unknown session, and a source that is not a name.
                        (dict(source="missing"), None),
                        (dict(source=1), "Expected source session name"),
                        (dict(source=["$1"]), "Expected source session name"),
                    )
                    for attempt in range(2):
                        for extra, message in wrong:
                            result = dest.action(
                                "session_transfer", tab=created, destination="$2", **extra
                            )
                            self.assertEqual(result["type"], "error", (attempt, extra, result))
                            if message is not None:
                                self.assertEqual(result["message"], message, (attempt, extra))
                            self.assertEqual(memberships(), unchanged, (attempt, extra))

                    # The named source gives up one tab; the sender stays on $2.
                    result = dest.action(
                        "session_transfer", tab=created, destination="$2", source="$1"
                    )
                    self.assertNotEqual(result.get("type"), "error", result)
                    self.assertEqual(result["workspace"], "$2")
                    self.assertEqual(result["tab"], created)
                    self.assertFalse(result["source_empty"])
                    self.assertEqual(
                        memberships(), ({first["id"]}, {own["id"], created}, unchanged[2])
                    )
                    # Repeating it names a stale source: denied, nothing moves.
                    after_first = memberships()
                    for _ in range(2):
                        stale = dest.action(
                            "session_transfer", tab=created, destination="$2", source="$1"
                        )
                        self.assertEqual(stale["type"], "error", stale)
                        self.assertEqual(stale["message"], "Tab is not in this session")
                        self.assertEqual(memberships(), after_first)

                    # The last tab empties the named source, which is removed.
                    result = dest.action(
                        "session_transfer", tab=first["tab"], destination="$2", source="$1"
                    )
                    self.assertNotEqual(result.get("type"), "error", result)
                    self.assertEqual(result["workspace"], "$2")
                    self.assertTrue(result["source_empty"])
                    self.assertEqual(
                        origin.until(lambda m: m.get("type") == "session_closed")["workspace"],
                        "$1",
                    )
                    received = {p["id"]: p for p in dest.sync()["panes"]}
                    self.assertEqual(set(received), {own["id"], first["id"], created})
                    self.assertNotIn("$1", [s["id"] for s in dest.available_sessions])
                    self.assertIn("$2", [s["id"] for s in dest.available_sessions])
                    self.assertEqual(
                        {p["id"] for p in bystander.sync()["panes"]}, unchanged[2]
                    )
                    # A source that no longer exists is denied too.
                    gone = dest.action(
                        "session_transfer", tab=created, destination="$3", source="$1"
                    )
                    self.assertEqual(gone["type"], "error", gone)
                    self.assertEqual({p["id"] for p in dest.sync()["panes"]}, set(received))

                    # The sender keeps using its session: moved PTYs, same
                    # processes, earlier output, and fresh input on each pane.
                    for pane_id in (first["id"], created):
                        self.assertEqual(received[pane_id]["pid"], before[pane_id]["pid"])
                        self.assertTrue(_is_process_alive(received[pane_id]["pid"]))
                    _wait_history(dest, created, marker)
                    for pane_id in (own["id"], first["id"], created):
                        fresh = f"named-source-after-{pane_id}"
                        self.assertEqual(
                            dest.action("text", pane_id, text=_echo_command(fresh))["type"], "ack"
                        )
                        _wait_history(dest, pane_id, fresh)
                    # Another client can still join the destination with every pane.
                    self.assertEqual(
                        {p["id"] for p in peer("2").topology["panes"]}, set(received)
                    )
                    self.assertIsNone(owner.process.poll())
                finally:
                    for client in clients:
                        client.socket.close()

    @unittest.skipIf(os.name == "nt", "cmd.exe cannot print OSC 9")
    def test_moved_panes_never_replay_old_notifications_to_destination_viewers(self):
        """A pane moved into a session must not
        re-deliver its stored notifications to that session's viewers. Only
        notifications printed after the move arrive, once each.

        Ordering is deterministic: one socket delivers in order, and stored
        notifications are sent oldest first, so any replay of the old note
        reaches a viewer before the new note does."""
        with _short_temp_dir("gft-nt-") as tmp:
            directory = Path(tmp)
            env = _isolated_env(directory)
            with PrivateServer(env, directory, TEST_SHELL) as owner:
                local = json.loads(owner.descriptor.read_text())["local"]
                clients = []

                def peer(*args, **kwargs):
                    value = Listener(local, *args, **kwargs)
                    clients.append(value)
                    return value

                def note(client, pane_id, body):
                    self.assertEqual(
                        client.action("text", pane_id, text=_notify_command(body))["type"], "ack"
                    )

                def arrived(client, pane_id, body):
                    client.until(
                        lambda m: m.get("type") == "notification"
                        and m.get("session") == pane_id
                        and m.get("body") == body
                    )

                try:
                    origin, dest = peer(new=True), peer(new=True)
                    self.assertEqual((origin.workspace, dest.workspace), ("$1", "$2"))
                    watcher = peer("2")
                    self.assertEqual(watcher.workspace, "$2")
                    viewers = (dest, watcher)
                    own_tab = dest.topology["panes"][0]["tab"]

                    # Whole tab, named source, sender attached to the destination;
                    # then one pane, which pane transfers always do.
                    whole = origin.action("create", kind="tab")["created"]
                    host = origin.action("create", kind="tab")["created"]
                    split = origin.action("create", host, kind="pane")["created"]
                    origin.sync()
                    for pane_id in (whole, split):
                        note(origin, pane_id, f"old-note-{pane_id}")
                        arrived(origin, pane_id, f"old-note-{pane_id}")
                    for viewer in viewers:
                        viewer.sync()
                        self.assertEqual(viewer.notes, [], "another session's notes stay there")

                    def check(moved, request):
                        result = dest.action("session_transfer", **request)
                        self.assertNotEqual(result.get("type"), "error", result)
                        self.assertEqual(result["workspace"], "$2")
                        for viewer in viewers:
                            self.assertIn(moved, {p["id"] for p in viewer.sync()["panes"]})
                        fresh = f"new-note-{moved}"
                        note(dest, moved, fresh)
                        for viewer in viewers:
                            arrived(viewer, moved, fresh)
                            # Everything up to the new note: no replay, no duplicate.
                            self.assertEqual(viewer.bodies(moved), [fresh], (moved, viewer.notes))
                        for viewer in viewers:
                            viewer.sync()
                            self.assertEqual(viewer.bodies(moved), [fresh], (moved, viewer.notes))

                    with self.subTest("whole tab"):
                        check(whole, dict(tab=whole, destination="$2", source="$1"))

                    with self.subTest("pane"):
                        state = dest.action("workspace_get")["workspace_state"]
                        tabs = state.get("tabs")
                        settings = tabs.get(str(own_tab)) if isinstance(tabs, dict) else None
                        area = (settings or {}).get("area") or [0, 0, 1200, 800]
                        key = f"t{split}"
                        point = [area[0] + area[2] * 0.5, area[1] + area[3] * 0.5]
                        move = dict(
                            pane=key, source="$1", tab=host, destination="$2",
                            destination_tab=own_tab, expected_revision=state["revision"],
                            placement={
                                "point": point, "area": area, "restore_main": False,
                                "rectangles": {key: [point[0] - 100, point[1] - 60, 200, 120]},
                            },
                        )
                        stale = {"tab": host, "panes": [key, f"t{host}"]}
                        refused = dest.action("session_transfer", **move, expected_move=stale)
                        self.assertEqual(refused["type"], "error", refused)
                        check(split, dict(move, expected_move={"tab": host, "panes": [key]}))

                    # The origin keeps its own notifications and sees none of the moved ones.
                    self.assertEqual(origin.bodies(whole), [f"old-note-{whole}"])
                    self.assertEqual(origin.bodies(split), [f"old-note-{split}"])
                    self.assertIsNone(owner.process.poll())
                finally:
                    for client in clients:
                        client.socket.close()

    def test_vanished_remembered_session_falls_back_to_the_oldest(self):
        with _short_temp_dir("gft-fb-") as tmp:
            directory = Path(tmp)
            env = _isolated_env(directory)
            with PrivateServer(env, directory, TEST_SHELL) as owner:
                local = json.loads(owner.descriptor.read_text())["local"]
                clients = []

                def peer(*args, **kwargs):
                    value = Peer(local, *args, **kwargs)
                    clients.append(value)
                    return value

                try:
                    self.assertEqual(
                        (peer(new=True).workspace, peer(new=True).workspace), ("$1", "$2")
                    )
                    # An existing remembered session is joined as requested.
                    self.assertEqual(peer("2", fallback=True).workspace, "$2")
                    # A vanished one joins the oldest session, not a new empty one.
                    gone = peer("gone", fallback=True)
                    self.assertEqual(gone.workspace, "$1")
                    self.assertNotIn("gone", [s["name"] for s in gone.available_sessions])
                    # Explicit names keep creating sessions without the flag.
                    fresh = peer("fresh")
                    self.assertEqual(fresh.workspace, "$3")
                    self.assertEqual(next(s for s in fresh.available_sessions if s["id"] == "$3")["name"], "fresh")
                    self.assertIsNone(owner.process.poll())
                finally:
                    for client in clients:
                        client.socket.close()

    def test_starting_frontend_resumes_the_session_a_frontend_showed_last(self):
        with _short_temp_dir("gft-rs-") as tmp:
            directory = Path(tmp)
            env = _isolated_env(directory)
            with PrivateServer(env, directory, TEST_SHELL) as owner:
                local = json.loads(owner.descriptor.read_text())["local"]
                clients = []

                def peer(*args, **kwargs):
                    value = Peer(local, *args, **kwargs)
                    clients.append(value)
                    return value

                def show(client):
                    client.send(dict(type="frontend_register", generation=1, request="show"))
                    client.until(lambda m: m.get("request") == "show")

                try:
                    # Nothing to resume: a fresh unnamed session, never a stale
                    # name revived or an error for a vanished `$N`.
                    first = peer("", fallback=True)
                    self.assertEqual(first.workspace, "$1")
                    stale = peer("$7", fallback=True)
                    self.assertEqual(stale.workspace, "$1")
                    second = peer(new=True)
                    self.assertEqual(second.workspace, "$2")
                    # Without a frontend's view the oldest session is resumed.
                    self.assertEqual(peer("", fallback=True).workspace, "$1")
                    # The session a frontend shows is the one a starting frontend resumes.
                    show(second)
                    self.assertEqual(peer("", fallback=True).workspace, "$2")
                    show(first)
                    self.assertEqual(peer("", fallback=True).workspace, "$1")
                    # A new session is still available on request.
                    self.assertEqual(peer(new=True).workspace, "$3")
                    second.sync()
                    names = [s["name"] for s in second.available_sessions]
                    self.assertNotIn("$7", names)
                    self.assertIsNone(owner.process.poll())
                finally:
                    for client in clients:
                        client.socket.close()


if __name__ == "__main__":
    unittest.main()
